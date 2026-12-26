//! neko 的 HTTP API。
//!
//! ```sh
//! neko-api --port 8000
//! ```
//!
//! 文件：啟動後打開 http://127.0.0.1:8000/docs

use std::path::PathBuf;
use std::sync::Arc;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use serde_json::{Map, Value, json};

use super::core::{self, py_float};
use super::model::{Cat, CatError, FOODS, IDEAL, bcs_of, food, need, simulate, unix_now};
use super::store::{StateReadError, Store};
use crate::fmt::round_to;

pub const OPENAPI: &str = include_str!("../../assets/openapi.json");

// ───────── 回應 ─────────

pub struct ApiError(StatusCode, Value);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, axum::Json(self.1)).into_response()
    }
}

fn detail(code: StatusCode, message: impl Into<String>) -> ApiError {
    ApiError(code, json!({ "detail": message.into() }))
}

impl From<StateReadError> for ApiError {
    fn from(e: StateReadError) -> Self {
        detail(StatusCode::INTERNAL_SERVER_ERROR, e.0)
    }
}

type ApiResult = Result<axum::Json<Value>, ApiError>;

/// 回傳格式裡宣告成 float 的欄位，整數也要輸出成小數（和 pydantic 一樣）。
const FLOAT_FIELDS: [&str; 13] = [
    "weight_kg",
    "ideal_kg",
    "need_kcal",
    "belly_kcal",
    "belly_pct",
    "joy",
    "fed_today_kcal",
    "age_days",
    "bowl_g",
    "belly_hours",
    "need_dry_g",
    "w",
    "need",
];

fn floats(mut v: Value) -> Value {
    if let Value::Object(m) = &mut v {
        for key in FLOAT_FIELDS {
            if let Some(Value::Number(n)) = m.get(key)
                && !n.is_f64()
                && let Some(f) = n.as_f64()
            {
                m.insert(key.into(), json!(f));
            }
        }
    }
    v
}

fn status(c: &Cat) -> Value {
    floats(core::status(c, None))
}

fn action(message: String, c: &Cat) -> Value {
    json!({ "message": message, "cat": status(c) })
}

// ───────── 驗證（錯誤格式與 FastAPI／pydantic 相同） ─────────

#[derive(Default)]
struct Errors(Vec<Value>);

#[derive(Clone, Copy)]
enum Bound {
    Gt(f64),
    Ge(f64),
    Le(f64),
}

fn number_json(x: f64) -> Value {
    if x.fract() == 0.0 && x.abs() < 1e15 { json!(x as i64) } else { json!(x) }
}

impl Errors {
    fn push(&mut self, kind: &str, loc: &[Value], msg: impl Into<String>, input: &Value, ctx: Option<Value>) {
        let mut e = Map::new();
        e.insert("type".into(), json!(kind));
        e.insert("loc".into(), Value::Array(loc.to_vec()));
        e.insert("msg".into(), json!(msg.into()));
        e.insert("input".into(), input.clone());
        if let Some(ctx) = ctx {
            e.insert("ctx".into(), ctx);
        }
        self.0.push(Value::Object(e));
    }

    fn missing(&mut self, loc: &[Value]) {
        self.push("missing", loc, "Field required", &Value::Null, None);
    }

    fn bounds(&mut self, loc: &[Value], x: f64, input: &Value, bounds: &[Bound]) -> bool {
        for &b in bounds {
            let (ok, kind, word, key, limit) = match b {
                Bound::Gt(l) => (x > l, "greater_than", "greater than", "gt", l),
                Bound::Ge(l) => (x >= l, "greater_than_equal", "greater than or equal to", "ge", l),
                Bound::Le(l) => (x <= l, "less_than_equal", "less than or equal to", "le", l),
            };
            if !ok {
                let shown = number_json(limit);
                self.push(kind, loc, format!("Input should be {word} {shown}"), input, Some(json!({ key: shown })));
                return false;
            }
        }
        true
    }

    fn float(&mut self, loc: &[Value], v: &Value, bounds: &[Bound]) -> Option<f64> {
        let x = match v {
            Value::Number(_) | Value::Bool(_) => py_float(v),
            Value::String(_) => match py_float(v) {
                Some(x) => Some(x),
                None => {
                    self.push(
                        "float_parsing",
                        loc,
                        "Input should be a valid number, unable to parse string as a number",
                        v,
                        None,
                    );
                    return None;
                }
            },
            _ => None,
        };
        let Some(x) = x else {
            self.push("float_type", loc, "Input should be a valid number", v, None);
            return None;
        };
        if !x.is_finite() {
            self.push("finite_number", loc, "Input should be a finite number", v, None);
            return None;
        }
        self.bounds(loc, x, v, bounds).then_some(x)
    }

    fn int(&mut self, loc: &[Value], v: &Value, bounds: &[Bound]) -> Option<i64> {
        let x = match v {
            Value::Bool(b) => Some(*b as i64),
            Value::Number(n) => match n.as_i64() {
                Some(i) => Some(i),
                None => {
                    let f = n.as_f64().unwrap_or(f64::NAN);
                    if f.fract() != 0.0 || !f.is_finite() {
                        self.push(
                            "int_from_float",
                            loc,
                            "Input should be a valid integer, got a number with a fractional part",
                            v,
                            None,
                        );
                        return None;
                    }
                    Some(f as i64)
                }
            },
            Value::String(s) => match s.trim().parse::<i64>() {
                Ok(i) => Some(i),
                Err(_) => {
                    self.push(
                        "int_parsing",
                        loc,
                        "Input should be a valid integer, unable to parse string as an integer",
                        v,
                        None,
                    );
                    return None;
                }
            },
            _ => None,
        };
        let Some(x) = x else {
            self.push("int_type", loc, "Input should be a valid integer", v, None);
            return None;
        };
        self.bounds(loc, x as f64, v, bounds).then_some(x)
    }

    fn string(&mut self, loc: &[Value], v: &Value, min: usize, max: usize) -> Option<String> {
        let Value::String(s) = v else {
            self.push("string_type", loc, "Input should be a valid string", v, None);
            return None;
        };
        let n = s.chars().count();
        if n < min {
            let unit = if min == 1 { "character" } else { "characters" };
            self.push(
                "string_too_short",
                loc,
                format!("String should have at least {min} {unit}"),
                v,
                Some(json!({"min_length": min})),
            );
            return None;
        }
        if n > max {
            let unit = if max == 1 { "character" } else { "characters" };
            self.push(
                "string_too_long",
                loc,
                format!("String should have at most {max} {unit}"),
                v,
                Some(json!({"max_length": max})),
            );
            return None;
        }
        Some(s.clone())
    }

    fn boolean(&mut self, loc: &[Value], v: &Value) -> Option<bool> {
        let b = match v {
            Value::Bool(b) => Some(*b),
            Value::Number(n) => match n.as_f64() {
                Some(0.0) => Some(false),
                Some(1.0) => Some(true),
                _ => None,
            },
            Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
                "0" | "off" | "f" | "false" | "n" | "no" => Some(false),
                "1" | "on" | "t" | "true" | "y" | "yes" => Some(true),
                _ => None,
            },
            _ => None,
        };
        if b.is_none() {
            let (kind, msg) = if matches!(v, Value::String(_) | Value::Number(_)) {
                ("bool_parsing", "Input should be a valid boolean, unable to interpret input")
            } else {
                ("bool_type", "Input should be a valid boolean")
            };
            self.push(kind, loc, msg, v, None);
        }
        b
    }

    fn finish(self) -> Result<(), ApiError> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(ApiError(StatusCode::UNPROCESSABLE_ENTITY, json!({ "detail": self.0 })))
        }
    }
}

fn body_loc(field: &str) -> [Value; 2] {
    [json!("body"), json!(field)]
}

/// 讀 JSON 物件主體；沒有主體、不是 JSON 或不是物件時回 422。
fn json_body(headers: &HeaderMap, body: &Bytes) -> Result<Map<String, Value>, ApiError> {
    let fail = |kind: &str, loc: &[Value], msg: &str, input: &Value, ctx: Option<Value>| {
        let mut errors = Errors::default();
        errors.push(kind, loc, msg, input, ctx);
        errors.finish().unwrap_err()
    };
    if body.is_empty() {
        return Err(fail("missing", &[json!("body")], "Field required", &Value::Null, None));
    }
    let is_json = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .map(|v| {
            let v = v.trim().to_ascii_lowercase();
            v == "application/json" || (v.starts_with("application/") && v.ends_with("+json"))
        })
        .unwrap_or(false);
    let value = if is_json {
        serde_json::from_slice::<Value>(body).map_err(|e| {
            let position = body.len().min(e.column().saturating_sub(1));
            fail(
                "json_invalid",
                &[json!("body"), json!(position)],
                "JSON decode error",
                &json!({}),
                Some(json!({ "error": e.to_string() })),
            )
        })?
    } else {
        Value::String(String::from_utf8_lossy(body).into_owned())
    };
    match value {
        Value::Object(m) => Ok(m),
        other => Err(fail(
            "model_attributes_type",
            &[json!("body")],
            "Input should be a valid dictionary or object to extract fields from",
            &other,
            None,
        )),
    }
}

fn present<'a>(m: &'a Map<String, Value>, key: &str) -> Option<&'a Value> {
    m.get(key)
}

// ───────── 端點 ─────────

#[derive(Clone)]
struct AppState {
    store: Arc<Store>,
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    tokio::task::spawn_blocking(f).await.expect("blocking task panicked")
}

fn cat_error(e: CatError, invalid: StatusCode) -> ApiError {
    match e {
        CatError::Dead(m) => detail(StatusCode::CONFLICT, m),
        CatError::Invalid(m) => detail(invalid, m),
    }
}

async fn get_cat(State(s): State<AppState>) -> ApiResult {
    let v = blocking(move || s.store.edit(None, true, |c| Ok::<_, ()>(status(c)))).await?;
    Ok(axum::Json(v.unwrap()))
}

async fn get_log(State(s): State<AppState>, Query(q): Query<Vec<(String, String)>>) -> ApiResult {
    let mut errors = Errors::default();
    let mut limit = 20;
    if let Some((_, v)) = q.iter().rev().find(|(k, _)| k == "limit")
        && let Some(n) = errors.int(&[json!("query"), json!("limit")], &json!(v), &[Bound::Ge(1.0), Bound::Le(60.0)])
    {
        limit = n as usize;
    }
    errors.finish()?;
    let v = blocking(move || {
        s.store.edit(None, true, |c| {
            let start = c.log.len().saturating_sub(limit);
            Ok::<_, ()>(Value::Array(c.log[start..].iter().map(|(a, b)| json!({"time": a, "message": b})).collect()))
        })
    })
    .await?;
    Ok(axum::Json(v.unwrap()))
}

async fn feed(State(s): State<AppState>, headers: HeaderMap, body: Bytes) -> ApiResult {
    let req = json_body(&headers, &body)?;
    let mut errors = Errors::default();
    let mut kind = "dry".to_string();
    if let Some(v) = present(&req, "food") {
        match v.as_str().filter(|f| food(f).is_some()) {
            Some(f) => kind = f.to_string(),
            None => errors.push(
                "literal_error",
                &body_loc("food"),
                "Input should be 'dry', 'wet' or 'treat'",
                v,
                Some(json!({"expected": "'dry', 'wet' or 'treat'"})),
            ),
        }
    }
    let grams = match present(&req, "grams") {
        None | Some(Value::Null) => None,
        Some(v) => errors.float(&body_loc("grams"), v, &[Bound::Gt(0.0), Bound::Le(500.0)]),
    };
    errors.finish()?;
    let food = food(&kind).unwrap();
    let r = blocking(move || {
        s.store.edit(None, false, |c| {
            let msg = c.feed(food, grams.unwrap_or(food.default_g), unix_now())?;
            Ok(action(msg, c))
        })
    })
    .await?;
    r.map(axum::Json).map_err(|e| cat_error(e, StatusCode::CONFLICT))
}

async fn pet(State(s): State<AppState>) -> ApiResult {
    let r = blocking(move || s.store.edit(None, false, |c| c.pet().map(|m| action(m, c)))).await?;
    r.map(axum::Json).map_err(|e| cat_error(e, StatusCode::CONFLICT))
}

async fn play(State(s): State<AppState>) -> ApiResult {
    let r = blocking(move || s.store.edit(None, false, |c| c.play(unix_now()).map(|m| action(m, c)))).await?;
    r.map(axum::Json).map_err(|e| cat_error(e, StatusCode::CONFLICT))
}

async fn rename(State(s): State<AppState>, headers: HeaderMap, body: Bytes) -> ApiResult {
    let req = json_body(&headers, &body)?;
    let mut errors = Errors::default();
    let name = match present(&req, "name") {
        None => {
            errors.missing(&body_loc("name"));
            None
        }
        Some(v) => errors.string(&body_loc("name"), v, 1, 12),
    };
    errors.finish()?;
    let name = name.unwrap();
    let r = blocking(move || s.store.edit(None, false, |c| c.rename(&name, unix_now()).map(|m| action(m, c)))).await?;
    // 死亡和名字不合法都是 ValueError，FastAPI 版一律回 422。
    r.map(axum::Json).map_err(|e| detail(StatusCode::UNPROCESSABLE_ENTITY, e.to_string()))
}

async fn advance(State(s): State<AppState>, headers: HeaderMap, body: Bytes) -> ApiResult {
    let req = json_body(&headers, &body)?;
    let mut errors = Errors::default();
    let hours = match present(&req, "hours") {
        None => {
            errors.missing(&body_loc("hours"));
            None
        }
        Some(v) => errors.float(&body_loc("hours"), v, &[Bound::Gt(0.0), Bound::Le(24.0 * 30.0)]),
    };
    errors.finish()?;
    let hours = hours.unwrap();
    let r = blocking(move || s.store.edit(None, false, |c| c.advance(hours, unix_now()).map(|m| action(m, c)))).await?;
    r.map(axum::Json).map_err(|e| cat_error(e, StatusCode::CONFLICT))
}

async fn rebirth(State(s): State<AppState>) -> ApiResult {
    let r = blocking(move || {
        s.store.edit(None, false, |c| {
            let m = c.rebirth(unix_now());
            Ok::<_, ()>(action(m, c))
        })
    })
    .await?;
    Ok(axum::Json(r.unwrap()))
}

async fn adopt(State(s): State<AppState>, headers: HeaderMap, body: Bytes) -> ApiResult {
    let req = json_body(&headers, &body)?;
    let mut errors = Errors::default();
    let name = match present(&req, "name") {
        None | Some(Value::Null) => None,
        Some(v) => errors.string(&body_loc("name"), v, 0, 12),
    };
    let confirm = match present(&req, "confirm") {
        None => Some(false),
        Some(v) => errors.boolean(&body_loc("confirm"), v),
    };
    errors.finish()?;
    if confirm != Some(true) {
        return Err(detail(StatusCode::BAD_REQUEST, "要帶 confirm: true，目前這隻貓會離開"));
    }
    let r = blocking(move || {
        s.store.edit(None, false, |c| {
            c.require_alive()?;
            *c = Cat::new(name.as_deref(), unix_now());
            Ok(action(format!("領養了 {}。", c.name), c))
        })
    })
    .await?;
    r.map(axum::Json).map_err(|e| cat_error(e, StatusCode::CONFLICT))
}

async fn foods() -> axum::Json<Value> {
    axum::Json(Value::Array(
        FOODS
            .iter()
            .map(|f| json!({"key": f.key, "label": f.label, "kcal_per_kg": f.kcal_per_kg, "default_g": f.default_g}))
            .collect(),
    ))
}

async fn nutrition(Query(q): Query<Vec<(String, String)>>) -> ApiResult {
    let mut errors = Errors::default();
    let loc = [json!("query"), json!("weight")];
    let weight = match q.iter().rev().find(|(k, _)| k == "weight") {
        None => {
            errors.missing(&loc);
            None
        }
        Some((_, v)) => errors.float(&loc, &json!(v), &[Bound::Gt(0.5), Bound::Le(15.0)]),
    };
    errors.finish()?;
    let weight = weight.unwrap();
    let nd = need(weight);
    let dry = food("dry").unwrap().kcal_per_kg;
    let wet = food("wet").unwrap().kcal_per_kg;
    Ok(axum::Json(json!({
        "weight_kg": weight,
        "need_kcal": round_to(nd, 1),
        "bcs": bcs_of(weight),
        "dry_g": round_to(nd / dry * 1000.0, 1),
        "wet_g": round_to(nd / wet * 1000.0, 1),
    })))
}

async fn sim(headers: HeaderMap, body: Bytes) -> ApiResult {
    let req = json_body(&headers, &body)?;
    let mut e = Errors::default();
    let field_f = |e: &mut Errors, key: &str, default: Option<f64>, bounds: &[Bound]| match present(&req, key) {
        None => {
            if default.is_none() {
                e.missing(&body_loc(key));
            }
            default
        }
        Some(v) => e.float(&body_loc(key), v, bounds),
    };
    let start = field_f(&mut e, "start_weight", Some(IDEAL), &[Bound::Gt(0.5), Bound::Le(15.0)]);
    let daily = field_f(&mut e, "daily_kcal", None, &[Bound::Gt(0.0), Bound::Le(2000.0)]);
    let int_field = |e: &mut Errors, key: &str, default: i64, bounds: &[Bound]| match present(&req, key) {
        None => Some(default),
        Some(v) => e.int(&body_loc(key), v, bounds),
    };
    let days = int_field(&mut e, "days", 90, &[Bound::Ge(1.0), Bound::Le(3650.0)]);
    let meals = int_field(&mut e, "meals_per_day", 3, &[Bound::Ge(1.0), Bound::Le(24.0)]);
    let jitter = match present(&req, "jitter") {
        None => Some(0.0),
        Some(v) => e.float(&body_loc("jitter"), v, &[Bound::Ge(0.0), Bound::Le(1.0)]),
    };
    let seed = match present(&req, "seed") {
        None | Some(Value::Null) => Some(None),
        Some(v) => e.int(&body_loc("seed"), v, &[]).map(Some),
    };
    e.finish()?;
    let (start, daily, days, meals, jitter, seed) = (start.unwrap(), daily.unwrap(), days.unwrap(), meals.unwrap(), jitter.unwrap(), seed.unwrap());
    let points = blocking(move || simulate(start, daily, days, meals, jitter, seed.map(|s| s as u64))).await;
    Ok(axum::Json(Value::Array(
        points
            .into_iter()
            .map(|p| json!({"day": p.day, "w": p.w, "bcs": p.bcs, "need": p.need, "dead": p.dead}))
            .collect(),
    )))
}

async fn openapi() -> Response {
    ([(header::CONTENT_TYPE, "application/json")], OPENAPI).into_response()
}

async fn docs() -> Html<&'static str> {
    Html(
        r#"<!DOCTYPE html>
<html>
<head>
<link type="text/css" rel="stylesheet" href="https://cdn.jsdelivr.net/npm/swagger-ui-dist@5/swagger-ui.css">
<title>neko API - Swagger UI</title>
</head>
<body>
<div id="swagger-ui"></div>
<script src="https://cdn.jsdelivr.net/npm/swagger-ui-dist@5/swagger-ui-bundle.js"></script>
<script>
const ui = SwaggerUIBundle({
    url: '/openapi.json',
    dom_id: '#swagger-ui',
    layout: 'BaseLayout',
    deepLinking: true,
    showExtensions: true,
    showCommonExtensions: true,
    presets: [SwaggerUIBundle.presets.apis, SwaggerUIBundle.SwaggerUIStandalonePreset],
})
</script>
</body>
</html>"#,
    )
}

async fn redoc() -> Html<&'static str> {
    Html(
        r#"<!DOCTYPE html>
<html>
<head>
<title>neko API - ReDoc</title>
<meta charset="utf-8"/>
<meta name="viewport" content="width=device-width, initial-scale=1">
<style>body { margin: 0; padding: 0; }</style>
</head>
<body>
<noscript>ReDoc requires Javascript to function. Please enable it to browse the documentation.</noscript>
<redoc spec-url="/openapi.json"></redoc>
<script src="https://cdn.jsdelivr.net/npm/redoc@2/bundles/redoc.standalone.js"> </script>
</body>
</html>"#,
    )
}

async fn not_found() -> ApiError {
    detail(StatusCode::NOT_FOUND, "Not Found")
}

pub fn create_app(store: Store) -> Router {
    let state = AppState { store: Arc::new(store) };
    let method_not_allowed = || async { detail(StatusCode::METHOD_NOT_ALLOWED, "Method Not Allowed") };
    Router::new()
        .route("/cat", get(get_cat))
        .route("/cat/log", get(get_log))
        .route("/cat/feed", post(feed))
        .route("/cat/pet", post(pet))
        .route("/cat/play", post(play))
        .route("/cat/rename", post(rename))
        .route("/cat/advance", post(advance))
        .route("/cat/rebirth", post(rebirth))
        .route("/cat/adopt", post(adopt))
        .route("/foods", get(foods))
        .route("/nutrition", get(nutrition))
        .route("/simulate", post(sim))
        .route("/openapi.json", get(openapi))
        .route("/docs", get(docs))
        .route("/redoc", get(redoc))
        .method_not_allowed_fallback(method_not_allowed)
        .fallback(not_found)
        .with_state(state)
}

const USAGE: &str = "usage: neko-api [-h] [--host HOST] [--port PORT] [--reload]";

pub fn main(args: &[String]) -> i32 {
    let (mut host, mut port) = ("127.0.0.1".to_string(), 8000u16);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let (flag, inline) = match a.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f, Some(v.to_string())),
            _ => (a.as_str(), None),
        };
        match flag {
            "-h" | "--help" => {
                println!("{USAGE}\n\nneko HTTP API\n\noptions:\n  -h, --help   show this help message and exit\n  --host HOST\n  --port PORT\n  --reload");
                return 0;
            }
            "--reload" => eprintln!("neko-api: --reload 在 Rust 版沒有作用，已忽略"),
            "--host" | "--port" => {
                let Some(value) = inline.or_else(|| it.next().cloned()) else {
                    eprintln!("{USAGE}\nneko-api: error: argument {flag}: expected one argument");
                    return 2;
                };
                if flag == "--host" {
                    host = value;
                } else {
                    match value.trim().parse() {
                        Ok(p) => port = p,
                        Err(_) => {
                            eprintln!("{USAGE}\nneko-api: error: argument --port: invalid int value: '{value}'");
                            return 2;
                        }
                    }
                }
            }
            _ => {
                eprintln!("{USAGE}\nneko-api: error: unrecognized arguments: {a}");
                return 2;
            }
        }
    }
    let path: PathBuf = super::store::default_path();
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("neko-api: {e}");
            return 1;
        }
    };
    runtime.block_on(async move {
        let listener = match tokio::net::TcpListener::bind((host.as_str(), port)).await {
            Ok(l) => l,
            Err(e) => {
                eprintln!("neko-api: 無法監聽 {host}:{port}：{e}");
                return 1;
            }
        };
        eprintln!("neko-api 在 http://{host}:{port} 上執行（文件：/docs）");
        match axum::serve(listener, create_app(Store::new(path))).await {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("neko-api: {e}");
                1
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    struct Client {
        app: Router,
        dir: tempfile::TempDir,
    }

    impl Client {
        fn new() -> Client {
            let dir = tempfile::tempdir().unwrap();
            Client {
                app: create_app(Store::new(dir.path().join("state.json"))),
                dir,
            }
        }

        fn path(&self) -> PathBuf {
            self.dir.path().join("state.json")
        }

        async fn call(&self, method: &str, uri: &str, body: Option<Value>) -> (u16, Value) {
            let mut req = Request::builder().method(method).uri(uri);
            let body = match body {
                Some(v) => {
                    req = req.header("content-type", "application/json");
                    Body::from(v.to_string())
                }
                None => Body::empty(),
            };
            let resp = self.app.clone().oneshot(req.body(body).unwrap()).await.unwrap();
            let code = resp.status().as_u16();
            let bytes = resp.into_body().collect().await.unwrap().to_bytes();
            (code, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
        }

        async fn get(&self, uri: &str) -> (u16, Value) {
            self.call("GET", uri, None).await
        }

        async fn post(&self, uri: &str, body: Value) -> (u16, Value) {
            self.call("POST", uri, Some(body)).await
        }
    }

    #[tokio::test]
    async fn get_cat_creates_state() {
        let c = Client::new();
        let (code, body) = c.get("/cat").await;
        assert_eq!(code, 200);
        assert_eq!(body["weight_kg"], json!(4.0));
        assert_eq!(body["bcs"], json!(5));
        assert_eq!(body["need_dry_g"], json!(63.0));
        let saved: Value = serde_json::from_str(&std::fs::read_to_string(c.path()).unwrap()).unwrap();
        assert_eq!(saved["name"], body["name"]);
    }

    #[tokio::test]
    async fn reads_existing_rust_state() {
        let c = Client::new();
        std::fs::write(
            c.path(),
            json!({"name": "芝麻", "w": 4.2, "belly": 100, "joy": 50, "log": [["11-17 11:40", "領養了 芝麻"]]}).to_string(),
        )
        .unwrap();
        let (_, body) = c.get("/cat").await;
        assert_eq!(body["name"], "芝麻");
        assert_eq!(body["hunger_rate"], 50);
        assert_eq!(body["appetite"], 50);
        assert!((body["weight_kg"].as_f64().unwrap() - 4.2).abs() <= 0.01);
    }

    #[tokio::test]
    async fn broken_state_returns_error_and_preserves_file() {
        let c = Client::new();
        std::fs::write(c.path(), b"{\"name\":").unwrap();
        let (code, body) = c.get("/cat").await;
        assert_eq!(code, 500);
        assert!(body["detail"].as_str().unwrap().contains("無法讀取貓咪存檔"));
        assert_eq!(std::fs::read(c.path()).unwrap(), b"{\"name\":");
    }

    #[tokio::test]
    async fn feed() {
        let c = Client::new();
        let (code, body) = c.post("/cat/feed", json!({"food": "wet", "grams": 40})).await;
        assert_eq!(code, 200);
        assert!(body["message"].as_str().unwrap().contains("40 克"));
        assert!((body["cat"]["fed_today_kcal"].as_f64().unwrap() - 40.0).abs() <= 0.1);
    }

    #[tokio::test]
    async fn feed_rejects_bad_food() {
        let c = Client::new();
        let (code, body) = c.post("/cat/feed", json!({"food": "pizza"})).await;
        assert_eq!(code, 422);
        assert_eq!(body["detail"][0]["type"], "literal_error");
        assert_eq!(body["detail"][0]["loc"], json!(["body", "food"]));
        let (code, body) = c.post("/cat/feed", json!({"grams": -5})).await;
        assert_eq!(code, 422);
        assert_eq!(body["detail"][0]["msg"], "Input should be greater than 0");
        assert_eq!(c.call("POST", "/cat/feed", None).await.0, 422);
        assert_eq!(c.post("/cat/feed", json!({"grams": "40"})).await.0, 200);
    }

    #[tokio::test]
    async fn fatal_feed_requires_rebirth() {
        let c = Client::new();
        assert_eq!(c.post("/cat/feed", json!({"grams": 500})).await.1["cat"]["dead"], true);
        assert_eq!(c.get("/cat").await.1["dead"], true);
        for (op, body) in [
            ("feed", json!({})),
            ("play", json!({})),
            ("pet", json!({})),
            ("advance", json!({"hours": 1})),
            ("adopt", json!({"confirm": true})),
        ] {
            assert_eq!(c.post(&format!("/cat/{op}"), body).await.0, 409, "{op}");
        }
        let reborn = c.post("/cat/rebirth", json!({})).await.1["cat"].clone();
        assert_eq!(reborn["dead"], false);
        assert!((0..=100).contains(&reborn["hunger_rate"].as_i64().unwrap()));
        assert!((1..=100).contains(&reborn["appetite"].as_i64().unwrap()));
        let current = c.get("/cat").await.1;
        assert_eq!(current["hunger_rate"], reborn["hunger_rate"]);
        assert_eq!(current["appetite"], reborn["appetite"]);
        assert_eq!(c.post("/cat/pet", json!({})).await.0, 200);
    }

    #[tokio::test]
    async fn pet_and_log() {
        let c = Client::new();
        c.call("POST", "/cat/pet", None).await;
        c.call("POST", "/cat/play", None).await;
        let log = c.get("/cat/log").await.1;
        assert_eq!(log.as_array().unwrap().last().unwrap()["message"], "玩了球");
        assert_eq!(c.get("/cat/log?limit=0").await.0, 422);
        assert_eq!(c.get("/cat/log?limit=1").await.1.as_array().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn play_when_starving() {
        let c = Client::new();
        c.post("/cat/advance", json!({"hours": 12})).await;
        assert_eq!(c.call("POST", "/cat/play", None).await.0, 409);
    }

    #[tokio::test]
    async fn rename() {
        let c = Client::new();
        assert_eq!(c.post("/cat/rename", json!({"name": "小黑"})).await.1["cat"]["name"], "小黑");
        let (code, body) = c.post("/cat/rename", json!({"name": "   "})).await;
        assert_eq!(code, 422);
        assert_eq!(body["detail"], "名字不能是空的");
        assert_eq!(c.post("/cat/rename", json!({"name": ""})).await.0, 422);
    }

    #[tokio::test]
    async fn adopt_needs_confirm() {
        let c = Client::new();
        assert_eq!(c.post("/cat/adopt", json!({})).await.0, 400);
        assert_eq!(c.post("/cat/adopt", json!({"name": "新貓", "confirm": true})).await.1["cat"]["name"], "新貓");
    }

    #[tokio::test]
    async fn nutrition() {
        let c = Client::new();
        let body = c.get("/nutrition?weight=4").await.1;
        assert_eq!(body, json!({"weight_kg": 4.0, "need_kcal": 237.6, "bcs": 5, "dry_g": 62.5, "wet_g": 237.6}));
        assert_eq!(c.get("/nutrition").await.1["detail"][0]["type"], "missing");
    }

    #[tokio::test]
    async fn simulate() {
        let c = Client::new();
        let pts = c.post("/simulate", json!({"daily_kcal": 300, "days": 30})).await.1;
        let pts = pts.as_array().unwrap();
        assert_eq!(pts.len(), 31);
        assert!(pts[30]["w"].as_f64().unwrap() > pts[0]["w"].as_f64().unwrap());
        let (code, body) = c.post("/simulate", json!({"daily_kcal": 300, "days": 2.5})).await;
        assert_eq!(code, 422);
        assert_eq!(body["detail"][0]["type"], "int_from_float");
    }

    #[tokio::test]
    async fn foods_docs_and_unknown_routes() {
        let c = Client::new();
        let foods = c.get("/foods").await.1;
        assert_eq!(foods[0], json!({"key": "dry", "label": "乾糧", "kcal_per_kg": 3800.0, "default_g": 10.0}));
        assert_eq!(c.get("/openapi.json").await.1["info"]["title"], "neko API");
        assert_eq!(c.get("/nope").await, (404, json!({"detail": "Not Found"})));
        assert_eq!(c.get("/cat/feed").await.0, 405);
    }
}

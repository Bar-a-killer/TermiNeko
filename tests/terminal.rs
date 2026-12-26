//! Compatibility with recorded output of the earlier renderers and the Claude Code wire format.

use std::process::Command;

use base64::Engine;
use sha2::{Digest, Sha256};

fn neko(state: Option<&std::path::Path>, args: &[&str]) -> String {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_neko"));
    cmd.args(args).env_remove("NEKO_CORE").env("NEKO_NOW", "1763370004");
    if let Some(state) = state {
        cmd.env("NEKO_STATE", state);
    }
    let out = cmd.output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap()
}

fn core(state: &std::path::Path, args: &[&str]) -> serde_json::Value {
    let out = Command::new(env!("CARGO_BIN_EXE_neko-core"))
        .args(args)
        .env("NEKO_STATE", state)
        .output()
        .unwrap();
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn reference_poses() {
    for (args, digest) in [
        (
            &["walk", "-1", "1", "2.3"][..],
            "02f64a1f71e5579ade1fca609a17a30541c0f57e87c651a4d1a12faf6b7fa56c",
        ),
        (&["happy", "0", "2"], "a82ee90ee9d0ee9eba26623de0bff12e4a89c058d6c7be2114d015c40e426c75"),
        (
            &["sit", "0.4", "1.5", "0", "0.6"],
            "4a16151d80d73e21f2ed9791f7fa4c8c4de312aa911f64d61f793687b647b9f9",
        ),
    ] {
        let out = neko(None, &[&["pose"], args].concat());
        assert_eq!(hex::encode(Sha256::digest(out.as_bytes())), digest, "{args:?}");
    }
}

#[test]
fn claude_raster() {
    let dir = tempfile::tempdir().unwrap();
    let out = neko(Some(&dir.path().join("state.json")), &["raster", "60", "1"]);
    let lines: Vec<&str> = out.lines().collect();
    let [size, caption, encoded] = lines[..] else { panic!("{out}") };
    let cells = base64::engine::general_purpose::STANDARD.decode(encoded).unwrap();
    assert_eq!(size, "60 11");
    assert!(caption.contains('\t'));
    assert_eq!(cells.len(), 60 * 11 * 12);
    assert_eq!(
        hex::encode(Sha256::digest(&cells)),
        "c0ed20e4acef9da7ef089b2af88bb39c84368d59b669b9e36ef0c57d8f2be005"
    );
}

#[test]
fn dead_cat_has_no_raster_or_portrait_until_rebirth() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state.json");
    assert_eq!(core(&state, &["feed", "dry", "500"])["cat"]["dead"], true);
    assert_eq!(neko(Some(&state), &["raster", "60"]), "");
    assert!(neko(Some(&state), &["portrait"]).starts_with("已死亡"));
    assert_eq!(core(&state, &["rebirth"])["cat"]["dead"], false);
    assert!(neko(Some(&state), &["raster", "60"]).starts_with("60 11\n"));
}

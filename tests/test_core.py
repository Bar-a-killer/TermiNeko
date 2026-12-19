"""neko-core（終端機版和 Claude Code 外掛用的操作）和分幾口吃的規則。"""

import json
import subprocess
import sys
from unittest.mock import call, patch

import pytest

from neko_api import cli, core
from neko_api.model import FOODS, Cat, need
from neko_api.store import Store

NOW = 1_800_000_000.0


@pytest.fixture
def store(tmp_path):
    return Store(tmp_path / "state.json")


# ───────── 模型：碗和分幾口吃 ─────────


def test_put_in_bowl_does_not_eat():
    c = Cat.new("測試", now=NOW)
    belly = c.belly
    msg = c.put_in_bowl(FOODS["dry"], 10)
    assert "10 克乾糧" in msg
    assert c.bowl_g == 10 and c.bowl_kcal == pytest.approx(38)
    assert c.belly == belly


def test_eat_from_bowl_bite_by_bite_matches_eating_at_once():
    a = Cat.new("一口一口", now=NOW)
    b = Cat.new("一次吃完", now=NOW)
    for c in (a, b):
        c.put_in_bowl(FOODS["wet"], 40)
    msgs = [a.eat_from_bowl(3, NOW) for _ in range(20)]
    b.finish_bowl(NOW)
    assert a.belly == pytest.approx(b.belly)
    assert a.w == pytest.approx(b.w)
    # 只有吃到碗空的那一口回傳訊息，整餐只記一筆
    done = [m for m in msgs if m]
    assert done == ["一口一口 吃了 40 克（40 kcal）"]
    assert a.log[-1][1] == "吃了 40 克（40 kcal）"
    assert a.meal_g == a.meal_kcal == 0


def test_eat_from_bowl_overfull_meal():
    c = Cat.new("測試", now=NOW)
    c.belly = need(c.w) * 1.5 - 12
    c.put_in_bowl(FOODS["dry"], 20)
    assert c.eat_from_bowl(2, NOW) is None and not c.dead
    assert "死亡" in c.eat_from_bowl(2, NOW)
    assert c.bowl_g == c.bowl_kcal == c.meal_g == c.meal_kcal == 0
    assert c.finish_bowl(NOW) is None
    assert len(c.log) == 2


def test_eat_from_empty_bowl():
    c = Cat.new("測試", now=NOW)
    assert c.eat_from_bowl(5, NOW) is None


def test_advance():
    c = Cat.new("測試", now=NOW)
    born = c.born
    assert c.advance(2, NOW) == "快轉 2 小時。"
    assert c.born == born - 7200


def test_meal_survives_save_and_load():
    c = Cat.new("測試", now=NOW)
    c.put_in_bowl(FOODS["dry"], 10)
    c.eat_from_bowl(4, NOW)
    d = Cat.from_dict(c.to_dict(), NOW)
    assert d.meal_g == pytest.approx(4) and d.bowl_g == pytest.approx(6)


# ───────── core.run ─────────


def test_fatal_feed_persists_until_explicit_rebirth(store):
    core.run({"op": "adopt"}, store, now=NOW)
    fed = core.run({"op": "feed", "food": "wet", "grams": 200}, store, now=NOW)
    assert 100 < fed["cat"]["belly_pct"] < 150
    assert fed["cat"]["weight_kg"] == 4.0

    capped = core.run({"op": "feed", "food": "wet", "grams": 200}, store, now=NOW)
    assert capped["cat"]["belly_pct"] == 150
    status = core.run({"op": "line"}, store, now=NOW)
    assert "肚子150%" in status["message"]
    assert capped["cat"]["dead"] and "死亡" in status["message"]
    later = NOW + 3 * 86400
    for op in ("feed", "pet", "play", "adopt", "advance"):
        result = core.run({"op": op, "hours": 6}, store, now=later)
        assert not result["ok"] and "重生" in result["error"]
    assert core.run({"op": "status"}, Store(store.path), now=later)["cat"] == capped["cat"]
    rebirth = core.run({"op": "rebirth"}, store, now=later)
    reborn = rebirth["cat"]
    assert not reborn["dead"] and reborn["belly_pct"] == 33.3
    assert reborn["name"] == capped["cat"]["name"] and reborn["age_days"] == 0
    logs = core.run({"op": "log"}, store, now=later)["log"]
    assert [entry["message"] for entry in logs[-2:]] == [capped["message"], rebirth["message"]]
    assert core.run({"op": "feed"}, store, now=later)["ok"]


def test_old_save_at_capacity_stays_dead_after_time_passes(store):
    old = Cat.new("小黑", NOW).to_dict()
    del old["dead"]
    old["belly"] = 1.5 * need(old["w"])
    store.path.write_text(json.dumps(old), encoding="utf-8")
    assert core.run({"op": "status"}, store, now=NOW + 86400)["cat"]["dead"]
    assert json.loads(store.path.read_text(encoding="utf-8"))["dead"]
    assert len(core.run({"op": "log"}, store, now=NOW + 86400)["log"]) == 2


@pytest.mark.parametrize("op", ["line", "feed"])
def test_offline_starvation_is_saved_on_first_access(store, op):
    old = Cat.new("小黑", NOW).to_dict()
    del old["empty_seconds"]
    store.path.write_text(json.dumps(old), encoding="utf-8")
    later = NOW + 3 * 86400
    result = core.run({"op": op}, store, now=later)
    assert result["ok"] == (op == "line")
    saved = store.load(later)
    assert saved.dead and saved.t == NOW + 32 * 3600
    line = core.run({"op": "line"}, store, now=later)
    assert "肚子0%" in line["message"] and line["cat"]["belly_pct"] == 0
    assert "飢餓而死亡" in line["cat"]["last_log"]
    assert len(saved.log) == 2
    core.run({"op": "rebirth"}, store, now=later)
    assert not store.load(later).dead and store.load(later).empty_seconds == 0


def test_fast_forward_continues_saved_starvation_timer(store):
    c = core.run({"op": "advance", "hours": 30}, store, now=NOW)["cat"]
    assert c["belly_pct"] == 0 and not c["dead"]
    reopened = Store(store.path)
    assert not core.run({"op": "status"}, reopened, now=NOW + 3599)["cat"]["dead"]
    dead = core.run({"op": "advance", "hours": 10}, reopened, now=NOW + 3600)["cat"]
    assert dead["dead"] and dead["age_days"] == round(32 / 24, 2)


def test_rebirth_traits_control_burn_and_feeding_after_reload(store):
    with patch("neko_api.model.random.randint", side_effect=[0, 100, 50, 1, 73, 50, 100, 73]) as roll:
        for rate, multiplier, appetite, meal_gain in [
            (0, 0.5, 100, 20),
            (50, 1.0, 1, 59.6),
            (73, 1.23, 50, 40),
            (100, 1.5, 73, 30.8),
        ]:
            result = core.run({"op": "rebirth"}, store, now=NOW)
            reborn = result["cat"]
            assert reborn["hunger_rate"] == rate
            assert reborn["appetite"] == appetite
            assert f"食慾為 {appetite} / 100" in result["message"]
            burn = need(reborn["weight_kg"]) * multiplier
            assert reborn["need_kcal"] == round(burn, 1)
            assert reborn["belly_hours"] == round(8 / multiplier, 1)
            assert reborn["need_dry_g"] == round(burn / (meal_gain / 40) / 3.8)

            # 重新開啟存檔後，自然過一小時再快轉一小時。
            reopened = Store(store.path)
            assert reopened.load().hunger_rate == rate
            later = core.run({"op": "advance", "hours": 1}, reopened, now=NOW + 3600)["cat"]
            assert later["hunger_rate"] == rate
            assert later["appetite"] == appetite
            belly = need(4.0) / 3 - burn * 2 / 24
            assert later["belly_kcal"] == round(belly, 1)
            fed = core.run({"op": "feed", "food": "wet", "grams": 40}, reopened, now=NOW + 3600)["cat"]
            assert fed["belly_kcal"] == round(belly + meal_gain, 1)
            assert fed["fed_today_kcal"] == 40
        assert roll.call_args_list == [call(0, 100), call(1, 100)] * 4


def test_status_fields(store):
    r = core.run({"op": "status"}, store, now=NOW)
    assert r["ok"]
    cat = r["cat"]
    for k in ("name", "mood", "face", "bcs", "body", "belly_hours", "need_dry_g", "need_formula", "last_log", "bowl_g"):
        assert k in cat
    assert cat["body"] == "理想"
    assert cat["need_formula"] == "70 × 4.00^0.75 × 1.2 = 238 kcal"


def test_leftover_bowl_is_eaten_on_next_load(store):
    # 舊版存檔可能留著沒吃完的碗：下一次讀的時候牠已經吃完了
    d = Cat.new("測試", now=NOW).to_dict()
    d["bowl_g"], d["bowl_kcal"] = 10, 38
    store.path.write_text(json.dumps(d), encoding="utf-8")
    r = core.run({"op": "status"}, store, now=NOW + 60)
    assert r["cat"]["bowl_g"] == 0
    assert r["cat"]["last_log"].endswith("吃了 10 克（38 kcal）")
    assert store.load().bowl_g == 0


@pytest.mark.parametrize("raw", [b'{"name":', b"{}", b'{"w":-1}', b"\xff"])
def test_queries_and_actions_preserve_broken_save(store, raw):
    store.path.write_bytes(raw)
    for op in ("line", "status", "feed"):
        assert "無法讀取貓咪存檔" in core.run({"op": op}, store)["error"]
        assert store.path.read_bytes() == raw


def test_queries_advance_time_without_rewriting_state(store):
    first = core.run({"op": "line"}, store, now=NOW)["cat"]
    original = store.path.read_bytes()
    stamp = store.path.stat().st_mtime_ns
    for op in ("line", "status", "log"):
        later = core.run({"op": op}, store, now=NOW + 3600)["cat"]
        assert later["belly_kcal"] < first["belly_kcal"]
        assert store.path.read_bytes() == original
        assert store.path.stat().st_mtime_ns == stamp


def test_log_limit_is_an_integer_between_one_and_sixty(store):
    for invalid in ("0.5", 1.5, 0, 61, True):
        assert "1～60 的整數" in core.run({"op": "log", "limit": invalid}, store)["error"]
    core.run({"op": "feed"}, store)
    assert len(core.run({"op": "log", "limit": "1"}, store)["log"]) == 1
    assert len(core.run({"op": "log", "limit": 60}, store)["log"]) == 2


def test_errors(store):
    assert core.run({"op": "nope"}, store)["error"] == "不認得的操作：nope"
    assert "沒有這種食物" in core.run({"op": "feed", "food": "pizza"}, store)["error"]
    assert not core.run({"op": "feed", "grams": -3}, store)["ok"]
    assert not core.run({"op": "rename", "name": "  "}, store)["ok"]


def test_play_when_starving(store):
    with store.edit(NOW) as c:
        c.belly = 0
    r = core.run({"op": "play"}, store, now=NOW)
    assert not r["ok"] and "餓到不想玩" in r["error"]


def test_line(store):
    r = core.run({"op": "line"}, store, now=NOW)
    assert r["message"].endswith("4.00kg 肚子33%")


# ───────── 指令列 ─────────


def test_cli_parse():
    assert cli._parse([]) == {"op": "status"}
    assert cli._parse(["feed", "wet", "30"]) == {"op": "feed", "food": "wet", "grams": "30"}
    assert cli._parse(["rename", "小", "黑"]) == {"op": "rename", "name": "小 黑"}
    assert cli._parse(["adopt"]) == {"op": "adopt", "name": None}


def _neko_core(args, tmp_path, stdin=None):
    env = {"NEKO_STATE": str(tmp_path / "state.json"), "HOME": str(tmp_path), "PATH": "", "PYTHONIOENCODING": "cp1252"}
    return subprocess.run(
        [sys.executable, "-m", "neko_api.cli", *args],
        input=stdin,
        capture_output=True,
        text=True,
        encoding="utf-8",
        env=env,
        check=False,
    )


def test_cli_one_shot(tmp_path):
    p = _neko_core(["feed", "wet"], tmp_path)
    assert p.returncode == 0
    assert json.loads(p.stdout)["message"].endswith("吃了 40 克（40 kcal）")
    p = _neko_core(["line"], tmp_path)
    assert p.returncode == 0 and "kg" in p.stdout and "肚子" in p.stdout and not p.stdout.startswith("{")
    p = _neko_core(["feed", "pizza"], tmp_path)
    assert p.returncode == 1 and not json.loads(p.stdout)["ok"]

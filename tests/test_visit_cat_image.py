from neko_terminal.animation import act, read_pane, state
from neko_visit.cat_image import cat_sprite, desktop_frame_x


def test_existing_cat_animation_can_be_drawn_as_transparent_desktop_sprite():
    frame = state(None, 1000, 48)
    image = cat_sprite(frame)
    assert image.mode == "RGBA"
    assert image.size == (96, 64)
    assert image.getbbox() is not None
    assert image.getpixel((0, 0))[3] == 0


def test_separate_desktop_cats_do_not_share_idle_motion_or_position():
    start = 1_800_000_000
    first = [state(None, start + elapsed, 160, idle_salt=1) for elapsed in range(120)]
    second = [state(None, start + elapsed, 160, idle_salt=2) for elapsed in range(120)]
    assert any((a.node, a.anim, a.x) != (b.node, b.anim, b.x) for a, b in zip(first, second, strict=True))
    assert desktop_frame_x(80, 1, 160) != desktop_frame_x(80, 2, 160)


def test_desktop_action_starts_from_its_own_idle_position(tmp_path, monkeypatch):
    timestamp = 1_800_000_283
    before = state(None, timestamp, 160, idle_salt=1).x
    assert before != state(None, timestamp, 160).x
    monkeypatch.setenv("NEKO_NOW", str(timestamp))
    pane = tmp_path / "pane.json"
    act("pet", 160, 1, "測試", pane, idle_salt=1)
    assert state(read_pane(pane, 160), timestamp, 160, idle_salt=1).x == before


def test_desktop_horizontal_stride_is_shorter_in_both_directions():
    home = desktop_frame_x(80, 45, 160)
    assert home == 85
    for delta in (-8, 8):
        assert desktop_frame_x(80 + delta, 45, 160) - home == delta * 0.875


def test_desktop_walk_and_run_take_longer_to_cover_the_same_route():
    from neko_terminal.animation import Script, movement_timeline

    script = Script(160)
    script.walk(100)
    script.walk(60, run=True)
    timed = movement_timeline(script, 0.875)
    for before, after in zip(script.segments, timed.segments, strict=True):
        if before.anim not in ("Walk", "Run"):
            assert before.duration == after.duration
            continue
        assert (before.x0, before.x1) == (after.x0, after.x1)
        assert abs(before.duration / after.duration - 0.875) < 1e-9


def test_blue_desktop_bowl_empties_without_moving():
    from neko_visit.cat_image import FoodBowl

    full = FoodBowl(0.6, 22, 1)
    empty = FoodBowl(0.6, 22, 0)
    assert full.left(1920) == empty.left(1920)
    for bowl in (full, empty):
        assert bowl.image().getpixel((8, 5)) == (91, 141, 217, 255)
    assert full.image().getpixel((8, 0)) == (154, 98, 50, 255)
    assert empty.image().getpixel((8, 0))[3] == 0


def test_first_bites_reach_food_above_the_rim_then_lower_as_the_bowl_empties():
    from neko_terminal.animation import action
    from neko_terminal.geometry import MUZZLE, primitives

    meal = action("eat", None, 160)
    start = meal.marks["eat0"]
    end = meal.marks["eat1"]
    heights = []
    for i in range(int((end - start) * 30)):
        elapsed = start + i / 30
        parts = primitives(meal.evaluate(elapsed, elapsed).pose)
        muzzle = parts[parts["part"] == MUZZLE]
        heights.append(min((muzzle["ay"] - muzzle["r1"]).min(), (muzzle["by"] - muzzle["r2"]).min()))

    assert min(heights[:60]) >= 4  # Top of the blue rim in scene.bowl_layer.
    assert min(heights[-30:]) < min(heights[:60])

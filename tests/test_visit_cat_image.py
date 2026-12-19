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
    assert home > 80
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


def test_chasing_cat_moves_until_it_reaches_the_ball_on_either_desktop_edge():
    from neko_terminal.animation import KEYS, action, movement_timeline

    distances = []
    for origin, salt, direction in [(81, 0, -1), (79, 80, 1), (110, 40, -1)]:
        chase = movement_timeline(action("play", (KEYS["Stand"], "Stand", origin, direction), 160), 0.875)
        run = next(seg for seg in chase.segments if seg.anim == "Run")
        distance = abs(desktop_frame_x(run.x1, salt, 160) - desktop_frame_x(run.x0, salt, 160))
        distances.append((distance, run.duration))
        ball = desktop_frame_x(chase.ball[1], salt, 160)
        previous = desktop_frame_x(run.x0, salt, 160)
        for step in range(1, 31):
            t = run.start + run.duration * step / 31
            frame = chase.evaluate(t, t)
            position = desktop_frame_x(frame.x, salt, 160)
            assert direction * (position - previous) > 0, (position, previous, ball)
            assert direction * (ball - position) > 0
            previous = position

    short_distance, short_duration = distances[0]
    long_distance, long_duration = distances[-1]
    assert long_distance > short_distance
    assert abs(long_duration / short_duration - long_distance / short_distance) < 1e-9


def test_landed_ball_stays_within_paw_reach_at_different_screen_sizes_and_zoom():
    from neko_terminal.animation import KEYS, Playback, action
    from neko_visit.cat_image import PlayBall

    for origin, direction in [(81, -1), (79, 1)]:
        chase = action("play", (KEYS["Stand"], "Stand", origin, direction), 160)
        caught = next(segment.start for segment in chase.segments if segment.caption == "抓到球了")
        frame = state(Playback(0, 160, chase), caught, 160)
        x, offset = frame.ball_anchor
        prop = PlayBall(desktop_frame_x(x, 0, 160) / 160, frame.ball[1] * 2, offset * 2)
        for width, scale in [(800, 0.5), (1920, 1), (3840, 5)]:
            cat_center = desktop_frame_x(frame.x, 0, 160) / 160 * width
            ball_center = prop.left(width, scale=scale) + 4 * scale
            reach = direction * (ball_center - cat_center) / scale
            assert 12 <= reach <= 16

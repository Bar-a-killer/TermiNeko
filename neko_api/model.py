"""貓的模型：營養、心情、紀錄的所有計算都在這裡。

每日需求 = 70 × 體重^0.75 × 1.2（結紮成貓），體重每變化 1 kg ≈ 7000 kcal。
所有跟時間有關的函式都吃一個 `now`（Unix 秒），方便測試和模擬。
"""

from __future__ import annotations

import random
import time
from dataclasses import dataclass, field
from datetime import datetime
from enum import Enum

KCAL_PER_KG = 7000.0  # 體重每變化 1 kg 約等於 7000 kcal
BELLY_CAPACITY = 1.5  # 肚子最多存每日需求的 150%
LOW_SATIETY = 0.30  # 飽食度低於這個比例時開始減重
SURPLUS_STORAGE_RATE = 1.10  # 過飽時每消耗 1 kcal，同時儲存 1.1 kcal
FACTOR = 1.2  # 結紮成貓
IDEAL = 4.0  # 理想體重（kg）
FLOOR = IDEAL * 0.72  # 體重下限
STARVATION_SECONDS = 24 * 3600  # 飽食度連續歸零多久會死亡
LOG_LIMIT = 60  # 存檔時只保留最近幾筆紀錄
DEFAULT_NAME = "TCSG12"  # 新領養的貓沒取名時叫這個


def need(w: float) -> float:
    """體重 w 公斤的貓一天需要多少 kcal。"""
    return 70.0 * w**0.75 * FACTOR


def stamp(now: float) -> str:
    return datetime.fromtimestamp(now).strftime("%m-%d %H:%M")


def date_of(now: float) -> str:
    return datetime.fromtimestamp(now).strftime("%Y-%m-%d")


@dataclass(frozen=True)
class Food:
    key: str
    label: str
    kcal_per_kg: float
    default_g: float  # 沒指定份量時給多少克
    joy: float = 0.0  # 給的時候額外加多少心情


FOODS: dict[str, Food] = {
    "dry": Food("dry", "乾糧", 3800.0, 10.0),
    "wet": Food("wet", "濕食", 1000.0, 40.0),
    "treat": Food("treat", "零食", 3750.0, 4.0, joy=10.0),
}


class Mood(str, Enum):
    DEAD = "dead"
    STARVING = "starving"
    HUNGRY = "hungry"
    FULL = "full"
    BORED = "bored"
    HAPPY = "happy"
    OK = "ok"


FACES = {
    Mood.DEAD: "",
    Mood.STARVING: ">.<",
    Mood.HUNGRY: ";.;",
    Mood.FULL: "-.-",
    Mood.BORED: "-_-",
    Mood.HAPPY: "^.^",
    Mood.OK: "o.o",
}


class CatDeadError(ValueError):
    """這個操作需要等貓重生。"""


@dataclass
class Cat:
    name: str
    w: float  # 體重（kg）
    belly: float  # 肚子裡還有多少 kcal
    joy: float  # 心情 0–100
    born: float  # 領養時間（Unix 秒）
    t: float  # 上次計算到的時間
    fed_today: float  # 今天吃了多少 kcal
    day: str  # fed_today 是哪一天的
    log: list[tuple[str, str]] = field(default_factory=list)
    bowl_g: float = 0.0
    bowl_kcal: float = 0.0
    # 正在吃的這一餐（分幾口吃時，吃完碗才結算成一筆紀錄）
    meal_g: float = 0.0
    meal_kcal: float = 0.0
    dead: bool = False
    hunger_rate: int = 50  # 0–100，每次重生重新抽取，50 為原本的消耗速度
    appetite: int = 50  # 1–100，50 點時每口食物增加原本的飽食度
    empty_seconds: float = 0.0  # 飽食度連續為零的秒數

    # ───────── 建立與存讀 ─────────

    @classmethod
    def new(cls, name: str | None = None, now: float | None = None) -> Cat:
        n = time.time() if now is None else now
        c = cls(
            name=name or DEFAULT_NAME,
            w=IDEAL,
            belly=need(IDEAL) / 3.0,
            joy=70.0,
            born=n,
            t=n,
            fed_today=0.0,
            day=date_of(n),
        )
        c.note(f"領養了 {c.name}", n)
        return c

    @classmethod
    def from_dict(cls, d: dict, now: float | None = None) -> Cat:
        """讀 state.json 的內容；格式壞掉或沒有體重就重新領養。"""
        n = time.time() if now is None else now
        w = d.get("w") if isinstance(d, dict) else None
        if not isinstance(w, (int, float)) or w <= 0:
            return cls.new(now=n)

        def f(k: str, default: float) -> float:
            x = d.get(k)
            if isinstance(x, (int, float)) and x == x and abs(x) != float("inf"):
                return float(x)
            return default

        def s(k: str, default: str) -> str:
            x = d.get(k)
            return x if isinstance(x, str) else default

        log = []
        for e in d.get("log") or []:
            if isinstance(e, list) and len(e) >= 2 and isinstance(e[0], str) and isinstance(e[1], str):
                log.append((e[0], e[1]))
        cat = cls(
            name=s("name", DEFAULT_NAME),
            w=f("w", IDEAL),
            belly=max(f("belly", 0.0), 0.0),
            joy=min(max(f("joy", 50.0), 0.0), 100.0),
            born=f("born", n),
            t=f("t", n),
            fed_today=f("fed_today", 0.0),
            day=s("day", date_of(n)),
            log=log,
            bowl_g=max(f("bowl_g", 0.0), 0.0),
            bowl_kcal=max(f("bowl_kcal", 0.0), 0.0),
            meal_g=max(f("meal_g", 0.0), 0.0),
            meal_kcal=max(f("meal_kcal", 0.0), 0.0),
            dead=d.get("dead") is True,
            hunger_rate=int(min(max(f("hunger_rate", 50), 0), 100)),
            appetite=int(min(max(f("appetite", 50), 1), 100)),
            empty_seconds=min(max(f("empty_seconds", 0.0), 0.0), STARVATION_SECONDS),
        )
        if not cat.dead and cat.belly >= BELLY_CAPACITY * need(cat.w):
            cat._die(cat.t)
        return cat

    def to_dict(self) -> dict:
        return {
            "name": self.name,
            "w": self.w,
            "belly": self.belly,
            "joy": self.joy,
            "born": self.born,
            "t": self.t,
            "fed_today": self.fed_today,
            "day": self.day,
            "bowl_g": self.bowl_g,
            "bowl_kcal": self.bowl_kcal,
            "meal_g": self.meal_g,
            "meal_kcal": self.meal_kcal,
            "dead": self.dead,
            "hunger_rate": self.hunger_rate,
            "appetite": self.appetite,
            "empty_seconds": self.empty_seconds,
            "log": [list(e) for e in self.log[-LOG_LIMIT:]],
        }

    # ───────── 規則 ─────────

    @property
    def burn_multiplier(self) -> float:
        return (50 + self.hunger_rate) / 100

    @property
    def satiety_multiplier(self) -> float:
        return (150 - self.appetite) / 100

    def note(self, msg: str, now: float | None = None) -> None:
        self.log.append((stamp(time.time() if now is None else now), msg))

    def pass_time(self, dt: float, now: float | None = None, *, fast_forward: bool = False) -> None:
        """經過 dt 秒，依飽食度增減體重，並更新熱量與心情。"""
        if self.dead:
            return
        n = time.time() if now is None else now
        daily_need = need(self.w)
        daily_burn = daily_need * self.burn_multiplier
        burned = daily_burn * (dt / 86400.0)
        surplus = self.belly - daily_need
        if surplus > 0.0 and burned > 0.0:
            storage_share = SURPLUS_STORAGE_RATE / (1.0 + SURPLUS_STORAGE_RATE)
            stored = min(burned * SURPLUS_STORAGE_RATE, surplus * storage_share)
            # 增重也會提高每日需求，預留這部分熱量給 100% 的門檻。
            extra_need = need(self.w + stored / KCAL_PER_KG) - daily_need
            stored = min(stored, max(surplus - extra_need, 0.0) * storage_share)
            self.w += stored / KCAL_PER_KG
            self.belly -= stored
        # 一次更新可能跨過 30%、肚子歸零和死亡三個時間點。
        need_before_loss = need(self.w)
        seconds_to_low = max(0.0, (self.belly - LOW_SATIETY * need_before_loss) / daily_burn * 86400.0)
        seconds_to_empty = self.belly / daily_burn * 86400.0
        seconds_to_death = seconds_to_empty + (STARVATION_SECONDS - self.empty_seconds)
        elapsed = min(dt, seconds_to_death)
        if elapsed >= seconds_to_empty:
            empty = elapsed - seconds_to_empty
            self.empty_seconds += empty
            self.belly = 0.0
        else:
            self.belly = max(0.0, self.belly - burned)
        low_seconds = max(0.0, elapsed - seconds_to_low)
        self.w = max(FLOOR, self.w - daily_burn * (low_seconds / 86400.0) / KCAL_PER_KG)
        if low_seconds and self.belly:
            # 飽食度以目前體重的需求為基準，減重時保留剩餘比例和歸零時間。
            self.belly *= need(self.w) / need_before_loss

        if fast_forward:
            self.born -= elapsed
        else:
            n -= dt - elapsed
        d = date_of(n)
        if d != self.day:
            self.day = d
            self.fed_today = 0.0
        self.joy = max(self.joy - 1.5 * elapsed / 3600.0, 0.0)
        # 以微秒精度判斷，避免分次更新的浮點誤差讓死亡延到下一次更新。
        if round(seconds_to_death - dt, 6) <= 0:
            self.empty_seconds = STARVATION_SECONDS
            self._die(n)

    def tick(self, now: float | None = None) -> None:
        """把真實時間算進去（上次計算到現在）。"""
        if self.dead:
            return
        n = time.time() if now is None else now
        if n <= self.t:
            return
        dt = n - self.t
        self.t = n
        self.pass_time(dt, n)

    def require_alive(self) -> None:
        if self.dead:
            raise CatDeadError(f"{self.name} 已死亡，請先讓貓咪重生。")

    def _die(self, now: float) -> None:
        self.dead = True
        self.t = now
        self.bowl_g = self.bowl_kcal = self.meal_g = self.meal_kcal = 0.0
        if self.belly == 0.0:
            self.note(f"{self.name} 飽食度連續 24 小時為 0%，因飢餓而死亡。", now)
        else:
            self.belly = BELLY_CAPACITY * need(self.w)
            self.note(f"{self.name} 飽食度達到 150%，因吃太撐而死亡。", now)

    def eat(self, kcal: float, now: float | None = None) -> float:
        """吃到容量上限時死亡，回傳這一口超出容量的 kcal。"""
        self.require_alive()
        capacity = BELLY_CAPACITY * need(self.w)
        multiplier = self.satiety_multiplier
        consumed = min(kcal, max(capacity - self.belly, 0.0) / multiplier)
        self.fed_today += consumed
        self.belly += kcal * multiplier
        if self.belly > 0.0:
            self.empty_seconds = 0.0
        if self.belly >= capacity:
            self._die(time.time() if now is None else now)
        return kcal - consumed

    def put_in_bowl(self, food: Food, grams: float) -> str:
        """放食物進碗裡（還沒吃）。零食會讓牠馬上開心一點。"""
        self.require_alive()
        kcal = grams * food.kcal_per_kg / 1000.0
        self.joy = min(self.joy + food.joy, 100.0)
        self.bowl_g += grams
        self.bowl_kcal += kcal
        return f"碗裡加了 {grams:.0f} 克{food.label}（{kcal:.0f} kcal）"

    def eat_from_bowl(self, grams: float, now: float | None = None) -> str | None:
        """從碗裡吃 grams 克（可以分幾口吃）。

        吃完或達到死亡門檻時回傳訊息，其餘情況回傳 None。
        """
        if self.dead or (self.bowl_g <= 0.0 and self.bowl_kcal <= 0.0):
            return None
        g = min(max(grams, 0.0), self.bowl_g)
        k = self.bowl_kcal * g / self.bowl_g if self.bowl_g > 0.0 else self.bowl_kcal
        self.bowl_g -= g
        self.bowl_kcal -= k
        if self.bowl_g < 0.05:
            # 碗底剩的一點點一起吃掉
            g += self.bowl_g
            k += self.bowl_kcal
            self.bowl_g = self.bowl_kcal = 0.0
        self.eat(k, now)
        if self.dead:
            return self.log[-1][1]
        self.meal_g += g
        self.meal_kcal += k
        if self.bowl_g > 0.0:
            return None
        g, k = self.meal_g, self.meal_kcal
        self.meal_g = self.meal_kcal = 0.0
        msg = f"吃了 {g:.0f} 克（{k:.0f} kcal）"
        self.joy = min(self.joy + 6.0, 100.0)
        self.note(msg, now)
        return f"{self.name} {msg}"

    def finish_bowl(self, now: float | None = None) -> str | None:
        """把碗裡的東西一次吃完，寫一筆紀錄，回傳訊息；碗是空的就回傳 None。"""
        return self.eat_from_bowl(self.bowl_g, now)

    def feed(self, food: Food, grams: float, now: float | None = None) -> str:
        """放食物進碗裡，貓馬上吃完。"""
        self.put_in_bowl(food, grams)
        return self.finish_bowl(now) or ""

    def pet(self) -> str:
        self.require_alive()
        self.joy = min(self.joy + 3.0, 100.0)
        return f"你摸了摸 {self.name}。"

    def play(self, now: float | None = None) -> str:
        """丟球。餓壞了不玩，會丟出 ValueError。"""
        self.require_alive()
        if self.belly <= 0.0:
            raise ValueError(f"{self.name} 餓到不想玩。先餵牠。")
        self.joy = min(self.joy + 18.0, 100.0)
        self.belly = max(self.belly - 6.0, 0.0)
        self.note("玩了球", now)
        return f"{self.name} 抓到球了！（消耗 6 kcal）"

    def advance(self, hours: float, now: float | None = None) -> str:
        """快轉時間（測試用）：年齡也跟著加。"""
        self.require_alive()
        dt = hours * 3600.0
        self.pass_time(dt, now, fast_forward=True)
        if self.dead:
            return self.log[-1][1]
        return f"快轉 {hours:g} 小時。"

    def rename(self, name: str, now: float | None = None) -> str:
        n = name.strip()[:12]
        if not n:
            raise ValueError("名字不能是空的")
        msg = f"{self.name} 改名叫 {n}"
        self.note(msg, now)
        self.name = n
        return msg

    def rebirth(self, now: float | None = None) -> str:
        new = Cat.new(self.name, now)
        new.hunger_rate = random.randint(0, 100)
        new.appetite = random.randint(1, 100)
        new.log = self.log
        msg = f"{self.name} 重生了！飢餓消耗度為 {new.hunger_rate} / 100，食慾為 {new.appetite} / 100。"
        new.note(msg, now)
        self.__dict__.update(new.__dict__)
        return msg

    # ───────── 狀態 ─────────

    def bcs(self) -> int:
        """體態分數 1–9，5 是理想；每偏離理想體重 10% 差一級。"""
        return min(max(round(5.0 + (self.w / IDEAL - 1.0) / 0.1), 1), 9)

    def mood(self) -> Mood:
        """心情只看肚子和陪伴；睡不睡覺由畫面那邊決定（Claude 跑很久、等 shell 指令時才睡）。"""
        if self.dead:
            return Mood.DEAD
        n = need(self.w)
        if self.belly <= 0.0:
            return Mood.STARVING
        if self.belly < n * 0.08:
            return Mood.HUNGRY
        if self.belly > n * 0.9:
            return Mood.FULL
        if self.joy < 25.0:
            return Mood.BORED
        if self.joy > 60.0:
            return Mood.HAPPY
        return Mood.OK

    def face(self) -> str:
        return FACES[self.mood()]


# ───────── 模擬（不碰存檔） ─────────


def simulate(
    start_w: float,
    daily_kcal: float,
    days: int,
    meals_per_day: int = 3,
    jitter: float = 0.0,
    seed: int | None = None,
) -> list[dict]:
    """用同一套規則跑 days 天，回傳每天結束時的體重。

    jitter：每餐份量隨機上下浮動的比例（0.1 = ±10%），模擬挑食或偷吃。
    """
    rng = random.Random(seed)
    c = Cat(name="sim", w=start_w, belly=need(start_w) / 3.0, joy=70.0, born=0.0, t=0.0, fed_today=0.0, day="sim")
    gap = 86400.0 / meals_per_day
    out = [{"day": 0, "w": round(c.w, 4), "bcs": c.bcs(), "need": round(need(c.w), 1), "dead": False}]
    for d in range(1, days + 1):
        for meal in range(1, meals_per_day + 1):
            meal_time = (d - 1) * 86400.0 + meal * gap
            c.pass_time(gap, meal_time)
            if c.dead:
                break
            portion = daily_kcal / meals_per_day
            if jitter:
                portion *= 1.0 + rng.uniform(-jitter, jitter)
            c.eat(portion, meal_time)
        out.append({"day": d, "w": round(c.w, 4), "bcs": c.bcs(), "need": round(need(c.w), 1), "dead": c.dead})
    return out

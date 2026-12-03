#!/usr/bin/env python3
"""Textures de Nexus : du pixel art 16 × 16 généré, dans un style « matériel informatique ».

Châssis gris foncé, voyants, et une couleur par niveau (cuivre, or, cyan). Le script écrit les PNG
dans assets/nexus/textures/ et fait pointer les modèles des blocs et des objets dessus. Il se
relance sans risque : même entrée, mêmes fichiers.

    python3 scripts/textures.py
"""

import json
import math
import os
import struct
import zlib

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
ASSETS = os.path.join(ROOT, "assets", "nexus")

# --- Palette -------------------------------------------------------------------------------------

CLEAR = (0, 0, 0, 0)
EDGE = (26, 28, 32)
DARK = (40, 43, 48)
BASE = (60, 64, 70)
LIGHT = (86, 91, 98)
SHINE = (118, 124, 132)
SLOT = (18, 20, 23)
LED_G = (90, 235, 110)
LED_R = (235, 80, 70)
LED_A = (245, 180, 50)
LED_B = (80, 170, 250)
WHITE = (230, 232, 236)
TIER = {1: (198, 116, 58), 2: (230, 190, 60), 3: (80, 222, 226)}


def shade(color, factor):
    return tuple(max(0, min(255, int(c * factor))) for c in color[:3])


# --- Toile ---------------------------------------------------------------------------------------


class Canvas:
    def __init__(self, fill=CLEAR):
        self.px = [[self.rgba(fill) for _ in range(16)] for _ in range(16)]

    @staticmethod
    def rgba(color):
        return tuple(color) if len(color) == 4 else (*color, 255)

    def set(self, x, y, color):
        if 0 <= x < 16 and 0 <= y < 16:
            self.px[y][x] = self.rgba(color)

    def rect(self, x0, y0, x1, y1, color):
        for y in range(y0, y1 + 1):
            for x in range(x0, x1 + 1):
                self.set(x, y, color)

    def frame(self, x0, y0, x1, y1, color):
        for x in range(x0, x1 + 1):
            self.set(x, y0, color)
            self.set(x, y1, color)
        for y in range(y0, y1 + 1):
            self.set(x0, y, color)
            self.set(x1, y, color)

    def disc(self, cx, cy, radius, color, inner=0.0):
        for y in range(16):
            for x in range(16):
                d = math.hypot(x - cx, y - cy)
                if inner <= d <= radius:
                    self.set(x, y, color)

    def line(self, x0, y0, x1, y1, color):
        steps = max(round(abs(x1 - x0)), round(abs(y1 - y0)), 1)
        for i in range(steps + 1):
            self.set(round(x0 + (x1 - x0) * i / steps), round(y0 + (y1 - y0) * i / steps), color)

    def save(self, path):
        raw = b"".join(b"\x00" + bytes(v for p in row for v in p) for row in self.px)

        def chunk(tag, data):
            return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF)

        data = (
            b"\x89PNG\r\n\x1a\n"
            + chunk(b"IHDR", struct.pack(">IIBBBBB", 16, 16, 8, 6, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(raw, 9))
            + chunk(b"IEND", b"")
        )
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "wb") as f:
            f.write(data)


def noise(x, y, seed=7):
    """Un grain fixe, pour que le métal ne soit pas plat."""
    h = (x * 374761393 + y * 668265263 + seed * 2147483647) & 0xFFFFFFFF
    h = (h ^ (h >> 13)) * 1274126177 & 0xFFFFFFFF
    return ((h >> 16) & 0xFF) / 255.0


def chassis(tier=None, base=BASE):
    """Un panneau de métal : bord sombre, reflet en haut à gauche, grain ; une bande de niveau."""
    c = Canvas()
    for y in range(16):
        for x in range(16):
            c.set(x, y, shade(base, 0.92 + 0.16 * noise(x, y)))
    c.frame(0, 0, 15, 15, EDGE)
    for i in range(1, 15):
        c.set(i, 1, shade(base, 1.25))
        c.set(1, i, shade(base, 1.18))
        c.set(i, 14, shade(base, 0.75))
        c.set(14, i, shade(base, 0.8))
    for x in (2, 13):
        for y in (2, 13):
            c.set(x, y, SHINE)
    if tier:
        c.rect(3, 13, 12, 13, TIER[tier])
    return c


def vents(c, y0, y1):
    for y in range(y0, y1 + 1, 2):
        for x in range(3, 13, 2):
            c.set(x, y, SLOT)


# --- Blocs ---------------------------------------------------------------------------------------


def rack_side(bays):
    c = chassis()
    height = 12 // bays
    for i in range(bays):
        y0 = 2 + i * height
        y1 = y0 + height - 2
        c.rect(2, y0, 13, y1, SLOT)
        c.rect(3, y0, 10, y0, DARK)
        c.set(12, y0 + (y1 - y0) // 2, LED_G if i % 3 else LED_B)
    return c


def rack_top():
    c = chassis()
    vents(c, 3, 12)
    return c


def drive_side():
    c = chassis()
    for y in (4, 9):
        c.rect(3, y, 12, y + 1, SLOT)
        c.rect(4, y, 6, y, DARK)
    c.set(12, 12, LED_G)
    return c


def pc_side():
    c = chassis(base=DARK)
    c.rect(2, 2, 13, 10, EDGE)
    c.rect(3, 3, 12, 9, (36, 82, 150))
    for y, length in ((4, 7), (6, 5), (8, 8)):
        c.rect(4, y, 3 + length, y, (130, 190, 250))
    c.rect(7, 11, 8, 12, LIGHT)
    c.rect(4, 13, 11, 13, LIGHT)
    return c


def port_face(tier, inward):
    c = chassis(tier)
    c.disc(7.5, 7.0, 5.2, shade(TIER[tier], 0.9))
    c.disc(7.5, 7.0, 4.2, SLOT)
    color = LED_G if inward else LED_A
    if inward:
        c.rect(7, 3, 8, 8, color)
        c.line(5, 7, 7, 9, color)
        c.line(10, 7, 8, 9, color)
    else:
        c.rect(7, 5, 8, 10, color)
        c.line(5, 6, 7, 4, color)
        c.line(10, 6, 8, 4, color)
    return c


def fabricator_side(tier):
    c = chassis(tier)
    for row in range(3):
        for col in range(3):
            x, y = 3 + col * 4, 2 + row * 4
            c.frame(x, y, x + 2, y + 2, shade(TIER[tier], 0.85))
            c.set(x + 1, y + 1, SLOT)
    return c


def automate_face():
    c = chassis()
    c.disc(7.5, 7.5, 5.5, LIGHT)
    for angle in range(0, 360, 45):
        rad = math.radians(angle)
        c.set(round(7.5 + 5.6 * math.cos(rad)), round(7.5 + 5.6 * math.sin(rad)), SHINE)
    c.disc(7.5, 7.5, 3.0, DARK)
    c.disc(7.5, 7.5, 1.4, LED_A)
    return c


def scheduler_side(on):
    c = chassis()
    c.disc(7.5, 7.0, 5.0, WHITE)
    c.disc(7.5, 7.0, 5.0, EDGE, inner=4.6)
    c.line(7, 7, 7, 3, EDGE)
    c.line(7, 7, 10, 8, EDGE)
    c.set(13, 13, LED_R if on else DARK)
    return c


def switch_side(tier):
    c = chassis(tier)
    ports = {1: 4, 2: 6, 3: 8}[tier]
    rows = 2 if tier > 1 else 1
    for row in range(rows):
        y = 4 + row * 4
        for i in range(ports):
            x = 2 + i * (12 // ports)
            c.rect(x, y, x + 1, y + 1, SLOT)
            c.set(x, y - 1, LED_G if (i + row) % 2 else LED_A)
    return c


def battery(color, tier=None):
    c = chassis(tier)
    c.rect(6, 2, 9, 2, LIGHT)
    c.frame(4, 3, 11, 13, SHINE)
    c.rect(5, 4, 10, 12, SLOT)
    for y in (6, 8, 10, 12):
        c.rect(5, y - 1, 10, y, color)
    return c


def exchanger_side():
    c = chassis()
    c.disc(7.5, 7.5, 6.0, SLOT)
    for angle in (20, 110, 200, 290):
        rad = math.radians(angle)
        c.line(7.5, 7.5, round(7.5 + 5 * math.cos(rad)), round(7.5 + 5 * math.sin(rad)), LIGHT)
    c.disc(7.5, 7.5, 1.5, SHINE)
    return c


def access_point_side(tier):
    c = chassis(tier)
    for radius in (2.0, 4.0, 6.0):
        for y in range(2, 11):
            for x in range(2, 14):
                if radius - 0.8 <= math.hypot(x - 7.5, y - 10.0) <= radius:
                    c.set(x, y, TIER[tier])
    c.disc(7.5, 10.0, 1.0, WHITE)
    return c


def satellite_top():
    c = chassis()
    c.disc(7.5, 7.5, 6.2, SHINE)
    c.disc(7.5, 7.5, 5.0, WHITE)
    c.disc(7.5, 7.5, 1.6, LED_B)
    return c


def satellite_side():
    c = chassis()
    c.rect(6, 4, 9, 13, DARK)
    c.disc(7.5, 3.0, 2.0, LED_B)
    return c


def charger_top():
    c = chassis()
    c.rect(5, 2, 10, 13, EDGE)
    c.rect(6, 3, 9, 11, (40, 120, 70))
    c.set(7, 12, LED_G)
    c.set(8, 12, LED_G)
    return c


def cable(color):
    c = Canvas()
    for y in range(16):
        for x in range(16):
            stripe = (x + y) % 4 == 0
            c.set(x, y, shade(color, (0.72 if stripe else 1.0) * (0.92 + 0.12 * noise(x, y, 3))))
    return c


def fiber(color):
    c = Canvas()
    for y in range(16):
        for x in range(16):
            core = 6 <= x <= 9 or 6 <= y <= 9
            c.set(x, y, shade(color, 1.25 if core else 0.8))
    return c


def bundle():
    c = Canvas()
    colors = [(200, 116, 58), (90, 200, 250), (230, 190, 60), (120, 210, 120)]
    for y in range(16):
        for x in range(16):
            c.set(x, y, colors[(x // 2 + y // 4) % 4] if (x + y) % 3 else shade(DARK, 1.2))
    return c


def warning():
    c = Canvas()
    for y in range(16):
        for x in range(16):
            c.set(x, y, LED_R if (x + y) // 3 % 2 else (60, 16, 14))
    return c


# --- Objets --------------------------------------------------------------------------------------


def floppy(body):
    c = Canvas()
    c.rect(2, 2, 13, 13, body)
    c.frame(2, 2, 13, 13, shade(body, 0.6))
    c.rect(5, 2, 10, 6, SHINE)
    c.rect(8, 3, 9, 5, DARK)
    c.rect(4, 9, 11, 12, WHITE)
    c.rect(5, 10, 9, 10, (150, 150, 160))
    c.set(12, 3, shade(body, 0.6))
    return c


def compact_disc(tint):
    c = Canvas()
    c.disc(7.5, 7.5, 6.8, (190, 196, 204))
    c.disc(7.5, 7.5, 5.6, tint, inner=3.6)
    c.disc(7.5, 7.5, 4.6, shade(tint, 1.3), inner=4.0)
    c.disc(7.5, 7.5, 2.0, (150, 156, 164))
    c.disc(7.5, 7.5, 0.9, CLEAR)
    c.set(4, 4, WHITE)
    return c


def hard_drive(tier):
    c = Canvas()
    c.rect(2, 3, 13, 12, SHINE)
    c.frame(2, 3, 13, 12, DARK)
    c.disc(7.0, 7.5, 3.6, WHITE)
    c.disc(7.0, 7.5, 1.0, DARK)
    c.line(11, 4, 8, 7, DARK)
    c.set(12, 11, TIER[tier])
    return c


def ssd(tier):
    c = Canvas()
    c.rect(2, 4, 13, 11, (30, 32, 36))
    c.frame(2, 4, 13, 11, EDGE)
    c.rect(3, 5, 12, 6, TIER[tier])
    for x in (4, 7, 10):
        c.rect(x, 8, x + 1, 9, (70, 74, 80))
    return c


def processor(die):
    c = Canvas()
    for i in range(3, 13, 2):
        for x, y in ((i, 1), (i, 14), (1, i), (14, i)):
            c.set(x, y, (220, 180, 70))
    c.rect(2, 2, 13, 13, (40, 90, 50))
    c.frame(2, 2, 13, 13, (24, 54, 30))
    c.rect(5, 5, 10, 10, die)
    c.frame(5, 5, 10, 10, shade(die, 0.6))
    c.set(6, 6, shade(die, 1.5))
    return c


def ram(label):
    c = Canvas()
    c.rect(1, 5, 14, 10, (40, 100, 55))
    c.frame(1, 5, 14, 10, (24, 60, 32))
    for x in (2, 5, 8, 11):
        c.rect(x, 6, x + 1, 8, (24, 24, 28))
    for x in range(2, 14, 2):
        c.set(x, 10, (220, 180, 70))
    c.rect(2, 9, 6, 9, label)
    return c


def usb_key():
    c = Canvas()
    c.rect(6, 1, 9, 4, SHINE)
    c.rect(7, 2, 7, 2, DARK)
    c.rect(8, 2, 8, 2, DARK)
    c.rect(5, 5, 10, 14, (34, 36, 42))
    c.frame(5, 5, 10, 14, EDGE)
    c.set(7, 12, LED_B)
    return c


def blade(detail):
    """Un serveur : une lame horizontale de baie, et ce qui le distingue."""
    c = Canvas()
    c.rect(1, 4, 14, 11, BASE)
    c.frame(1, 4, 14, 11, EDGE)
    c.rect(2, 5, 13, 5, LIGHT)
    detail(c)
    return c


def storage_detail(slots, accent):
    def draw(c):
        for i in range(slots):
            x = 3 + i * (10 // slots)
            c.rect(x, 7, x + 1, 9, SLOT)
        c.set(13, 10, accent)
    return draw


def compute_detail(c):
    c.rect(4, 6, 9, 10, (40, 90, 50))
    c.rect(5, 7, 8, 9, LED_B)
    c.set(12, 8, LED_G)


def network_detail(c):
    c.disc(7.5, 8.0, 2.6, LED_B)
    c.line(5, 8, 10, 8, DARK)
    c.line(7, 6, 7, 10, DARK)
    c.set(12, 10, LED_A)


def ups_detail(tier):
    def draw(c):
        c.frame(4, 6, 10, 10, SHINE)
        c.rect(5, 7, 5 + (2 if tier == 1 else 4), 9, LED_G)
        c.rect(11, 7, 11, 9, SHINE)
    return draw


def upgrade_kit(tier):
    c = Canvas()
    c.rect(2, 3, 13, 12, (40, 90, 50))
    c.frame(2, 3, 13, 12, (24, 54, 30))
    c.rect(7, 5, 8, 10, TIER[tier])
    c.rect(5, 7, 10, 8, TIER[tier])
    return c


def fan_item():
    c = Canvas()
    c.frame(2, 2, 13, 13, SHINE)
    c.disc(7.5, 7.5, 5.0, DARK)
    for angle in (0, 90, 180, 270):
        rad = math.radians(angle + 25)
        c.line(7.5, 7.5, round(7.5 + 4.5 * math.cos(rad)), round(7.5 + 4.5 * math.sin(rad)), LIGHT)
    c.disc(7.5, 7.5, 1.2, SHINE)
    return c


def radiator_item():
    c = Canvas()
    for x in range(2, 14, 2):
        c.rect(x, 2, x, 13, (200, 124, 70))
        c.rect(x + 1, 3, x + 1, 12, (120, 70, 40))
    c.rect(2, 13, 13, 13, (150, 90, 50))
    return c


def cpu_cooler_item():
    c = radiator_item()
    c.disc(7.5, 7.5, 4.0, DARK)
    for angle in (0, 120, 240):
        rad = math.radians(angle)
        c.line(7.5, 7.5, round(7.5 + 3.5 * math.cos(rad)), round(7.5 + 3.5 * math.sin(rad)), SHINE)
    return c


def pump_item():
    c = Canvas()
    c.rect(4, 3, 11, 12, (60, 110, 190))
    c.frame(4, 3, 11, 12, (30, 60, 110))
    c.rect(6, 1, 9, 2, SHINE)
    c.rect(1, 7, 3, 8, SHINE)
    c.rect(12, 7, 14, 8, SHINE)
    c.set(7, 6, WHITE)
    return c


def watercooling_item():
    c = Canvas()
    c.frame(2, 2, 13, 13, (70, 150, 240))
    c.frame(3, 3, 12, 12, (40, 100, 200))
    c.rect(5, 5, 10, 10, (200, 124, 70))
    for x in (5, 7, 9):
        c.rect(x, 5, x, 10, (120, 70, 40))
    return c


def smartphone_item():
    c = Canvas()
    c.rect(4, 1, 11, 14, (28, 30, 34))
    c.frame(4, 1, 11, 14, EDGE)
    c.rect(5, 2, 10, 12, (36, 82, 150))
    c.rect(6, 4, 9, 4, (130, 190, 250))
    c.rect(6, 6, 8, 6, (130, 190, 250))
    c.set(7, 13, SHINE)
    c.set(8, 13, SHINE)
    return c


# --- Ce qui s'écrit, et où les modèles pointent ---------------------------------------------------

BLOCKS = {
    "rack_side": rack_side(4),
    "large_rack_side": rack_side(6),
    "rack_top": rack_top(),
    "desktop_drive_side": drive_side(),
    "desktop_pc_side": pc_side(),
    "machine_top": rack_top(),
    "chassis": chassis(),
    "automate_face": automate_face(),
    "scheduler_side": scheduler_side(False),
    "scheduler_on_side": scheduler_side(True),
    "exchanger_side": exchanger_side(),
    "creative_ups_side": battery((200, 80, 220)),
    "satellite_antenna_top": satellite_top(),
    "satellite_antenna_side": satellite_side(),
    "phone_charger_top": charger_top(),
    "copper_cable_1": cable((198, 116, 58)),
    "copper_cable_2": cable((176, 184, 194)),
    "copper_cable_3": cable((230, 190, 60)),
    "fiber_1": fiber((80, 180, 240)),
    "fiber_2": fiber((170, 100, 240)),
    "bundle": bundle(),
    "out_of_range": warning(),
}
for tier in (1, 2, 3):
    BLOCKS[f"chassis_{tier}"] = chassis(tier)
    BLOCKS[f"import_port_{tier}_face"] = port_face(tier, True)
    BLOCKS[f"export_port_{tier}_face"] = port_face(tier, False)
    BLOCKS[f"fabricator_{tier}_side"] = fabricator_side(tier)
    BLOCKS[f"switch_{tier}_side"] = switch_side(tier)
    BLOCKS[f"access_point_{tier}_side"] = access_point_side(tier)
for tier in (1, 2):
    BLOCKS[f"ups_{tier}_side"] = battery(TIER[tier], tier)

ITEMS = {
    "usb_key": usb_key(),
    "fan": fan_item(),
    "radiator": radiator_item(),
    "cpu_cooler": cpu_cooler_item(),
    "pump": pump_item(),
    "watercooling": watercooling_item(),
    "smartphone": smartphone_item(),
    "storage_server": blade(storage_detail(2, LED_G)),
    "advanced_storage_server": blade(storage_detail(4, LED_A)),
    "compute_server": blade(compute_detail),
    "network_server": blade(network_detail),
    "ups_module_1": blade(ups_detail(1)),
    "ups_module_2": blade(ups_detail(2)),
    "upgrade_kit_2": upgrade_kit(2),
    "upgrade_kit_3": upgrade_kit(3),
}
for tier, body in ((1, (60, 90, 170)), (2, (60, 150, 80)), (3, (170, 50, 50))):
    ITEMS[f"floppy_disk_{tier}"] = floppy(body)
for tier, tint in ((1, (200, 120, 200)), (2, (120, 200, 230)), (3, (240, 200, 90))):
    ITEMS[f"cd_{tier}"] = compact_disc(tint)
for tier in (1, 2, 3):
    ITEMS[f"hard_drive_{tier}"] = hard_drive(tier)
    ITEMS[f"ssd_{tier}"] = ssd(tier)
for name, die in (
    ("basic", (150, 150, 156)),
    ("standard", (90, 200, 110)),
    ("advanced", (80, 150, 240)),
    ("pro", (170, 100, 230)),
    ("server", (230, 190, 60)),
    ("endgame", (240, 70, 70)),
):
    ITEMS[f"processor_{name}"] = processor(die)
for name, label in (("512mb", (198, 116, 58)), ("2gb", (190, 196, 204)), ("8gb", (230, 190, 60)), ("32gb", (80, 222, 226))):
    ITEMS[f"ram_{name}"] = ram(label)


def model(name):
    return os.path.join(ASSETS, "models", "block", f"{name}.json")


def write_json(path, value):
    with open(path, "w") as f:
        json.dump(value, f, indent=2, ensure_ascii=False)
        f.write("\n")


def column(name, end, side):
    write_json(model(name), {"parent": "minecraft:block/cube_column", "textures": {"end": f"nexus:block/{end}", "side": f"nexus:block/{side}"}})


def facing(name, face, other):
    textures = {"particle": f"nexus:block/{other}", "north": f"nexus:block/{face}"}
    for side in ("south", "east", "west", "up", "down"):
        textures[side] = f"nexus:block/{other}"
    write_json(model(name), {"parent": "minecraft:block/cube", "textures": textures})


def retexture(name, texture):
    """Un modèle à éléments (câble, faisceau) : seulement sa texture."""
    path = model(name)
    data = json.load(open(path))
    data["textures"] = {"texture": f"nexus:block/{texture}", "particle": f"nexus:block/{texture}"}
    write_json(path, data)


def main():
    for name, canvas in BLOCKS.items():
        canvas.save(os.path.join(ASSETS, "textures", "block", f"{name}.png"))
    for name, canvas in ITEMS.items():
        canvas.save(os.path.join(ASSETS, "textures", "item", f"{name}.png"))

    column("rack", "rack_top", "rack_side")
    column("large_rack", "rack_top", "large_rack_side")
    column("desktop_drive", "machine_top", "desktop_drive_side")
    column("desktop_pc", "machine_top", "desktop_pc_side")
    column("scheduler", "machine_top", "scheduler_side")
    column("scheduler_on", "machine_top", "scheduler_on_side")
    column("exchanger", "machine_top", "exchanger_side")
    column("creative_ups", "machine_top", "creative_ups_side")
    column("satellite_antenna", "satellite_antenna_top", "satellite_antenna_side")
    column("phone_charger", "phone_charger_top", "chassis")
    facing("automate", "automate_face", "chassis")
    for tier in (1, 2, 3):
        column(f"fabricator_{tier}", f"chassis_{tier}", f"fabricator_{tier}_side")
        column(f"switch_{tier}", f"chassis_{tier}", f"switch_{tier}_side")
        column(f"access_point_{tier}", f"chassis_{tier}", f"access_point_{tier}_side")
        facing(f"import_port_{tier}", f"import_port_{tier}_face", f"chassis_{tier}")
        facing(f"export_port_{tier}", f"export_port_{tier}_face", f"chassis_{tier}")
        for part in ("core", "side"):
            retexture(f"copper_cable_{tier}_{part}", f"copper_cable_{tier}")
    for tier in (1, 2):
        column(f"ups_{tier}", f"chassis_{tier}", f"ups_{tier}_side")
        for part in ("core", "side"):
            retexture(f"fiber_{tier}_{part}", f"fiber_{tier}")
    for name in os.listdir(os.path.join(ASSETS, "models", "block")):
        if name.startswith("bundle_arm") or name.startswith("bundle_core"):
            retexture(name[:-5], "bundle")
    retexture("bundle_out_of_range", "out_of_range")
    retexture("cable_out_of_range", "out_of_range")

    for name in ITEMS:
        write_json(
            os.path.join(ASSETS, "models", "item", f"{name}.json"),
            {"parent": "minecraft:item/generated", "textures": {"layer0": f"nexus:item/{name}"}},
        )
        write_json(
            os.path.join(ASSETS, "items", f"{name}.json"),
            {"model": {"type": "minecraft:model", "model": f"nexus:item/{name}"}},
        )
    print(f"{len(BLOCKS)} textures de blocs, {len(ITEMS)} d'objets")


if __name__ == "__main__":
    main()

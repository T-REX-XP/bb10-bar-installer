"""Render original BlackBerry handset artwork. Run with Pillow installed."""

from dataclasses import dataclass
from pathlib import Path

from PIL import Image, ImageDraw


@dataclass(frozen=True)
class Handset:
    width: float
    height: float
    screen_width: float
    screen_ratio: float
    screen_top: float
    corners: tuple[int, int, int, int]
    finish: str = "graphite"
    keyboard: str = ""
    chin: str = ""


SQUARE = 1
TOUCH = 16 / 9
Z10_SCREEN = 5 / 3
MODELS = {
    "passport": Handset(90.3, 128, 80.8, SQUARE, 16, (3, 3, 3, 3), "steel", "passport"),
    "passport-att": Handset(90.3, 131.5, 80.8, SQUARE, 16, (11, 11, 11, 11), "steel", "passport"),
    "passport-silver": Handset(90.5, 131.4, 80.8, SQUARE, 15, (3, 3, 9, 9), "silver", "passport", "silver"),
    "q10": Handset(66.8, 119.6, 55.7, SQUARE, 17, (12, 12, 15, 15), "steel", "frets"),
    "classic": Handset(72.4, 131.1, 62.9, SQUARE, 15.5, (11, 11, 12, 12), "steel", "trackpad"),
    "q5": Handset(66, 120, 55.7, SQUARE, 17, (9, 9, 9, 9), "red", "island"),
    "z10": Handset(65.6, 130, 54.9, Z10_SCREEN, 17.5, (8, 8, 8, 8), "graphite", chin="end-cap"),
    "z30": Handset(72, 140.7, 62.3, TOUCH, 12.5, (8, 8, 11, 11), "steel", chin="silver"),
    "z3": Handset(72.8, 140, 62.3, TOUCH, 13, (4, 4, 4, 4), "graphite", chin="flush"),
    "leap": Handset(72.8, 144, 62.3, TOUCH, 13, (4, 4, 4, 4), "slate", chin="lip"),
    "p9982": Handset(65.6, 131, 54.9, Z10_SCREEN, 20, (3, 3, 3, 3), "silver", chin="angular"),
    "p9983": Handset(67.1, 119, 55.7, SQUARE, 17, (3, 3, 5, 5), "silver", "faceted"),
    "generic": Handset(68, 127, 55, SQUARE, 19, (10, 10, 11, 11), "plum", "island"),
}
FINISHES = {
    "graphite": ("#57545f", "#23232d"),
    "steel": ("#9b99a6", "#25252e"),
    "silver": ("#d5d4db", "#3b3b48"),
    "slate": ("#747e89", "#282e37"),
    "red": ("#b95060", "#8d3549"),
    "plum": ("#927caa", "#49365e"),
}
SCALE = 4
ART_WIDTH, ART_HEIGHT = 152, 184


def render(handset: Handset, compact: bool = False) -> Image.Image:
    image = Image.new("RGBA", (ART_WIDTH * SCALE, ART_HEIGHT * SCALE))
    draw = ImageDraw.Draw(image)
    chassis_width, chassis_height = handset.width * 1.17, handset.height * 1.17
    x, y = (ART_WIDTH - chassis_width) / 2, (ART_HEIGHT - chassis_height) / 2
    right, bottom = x + chassis_width, y + chassis_height
    center = ART_WIDTH / 2
    trim, face = FINISHES[handset.finish]

    def pixels(values):
        return tuple(round(value * SCALE) for value in values)

    def panel(bounds, radius, fill, *, corners=(True, True, True, True)):
        draw.rounded_rectangle(pixels(bounds), round(radius * SCALE), fill, corners=corners)

    def line(points, color, width=1):
        draw.line([pixels(point) for point in points], fill=color, width=round(width * SCALE))

    def chassis(bounds, fill):
        radius = max(handset.corners)
        corners = tuple(value >= radius - 4 for value in handset.corners)
        panel(bounds, radius, fill, corners=corners)

    chassis((x + 1, y + 3, right + 1, bottom + 3), "#85769a42")
    chassis((x, y, right, bottom), "#201e2a")
    chassis((x + 1.3, y + 1.3, right - 1.3, bottom - 1.3), trim)
    edge = 3.2 if handset.finish == "silver" else 2.4
    chassis((x + edge, y + edge, right - edge, bottom - edge), face)
    if handset.chin == "end-cap":
        chassis((x + edge, y + edge, right - edge, bottom - edge), "#44434d")
        panel((x + edge, y + 15, right - edge, bottom - 14), 2, face)
    elif handset.chin in ("silver", "angular", "lip"):
        height = 10 if handset.chin != "lip" else 6
        shade = trim if handset.chin != "lip" else "#454b55"
        panel((x + 2, bottom - height - 2, right - 2, bottom - 2), 3, shade)

    screen_width = handset.screen_width * 1.17
    left = center - screen_width / 2
    top = y + handset.screen_top * 1.17
    screen_right = center + screen_width / 2
    screen_bottom = top + screen_width * handset.screen_ratio
    panel((left - 1.3, top - 1.3, screen_right + 1.3, screen_bottom + 1.3), 2, "#171621")
    panel((left, top, screen_right, screen_bottom), 1.4, "#554575" if compact else "#40345f")
    if not compact:
        draw.polygon(
            [pixels(point) for point in
             ((left + 1, top + 1), (screen_right - 1, top + 1), (left + 1, screen_bottom - 1))],
            fill="#544374",
        )
        panel((left + 1, top + 1, screen_right - 1, top + 4), 1, "#71608d")
        slots = 3 if handset.keyboard else 2
        start = center - (slots * 9 + (slots - 1) * 4) / 2
        for row in range(2):
            for col in range(slots):
                icon_x = start + col * 13
                icon_y = top + 13 + row * 13
                panel((icon_x, icon_y, icon_x + 9, icon_y + 9), 2,
                      ("#bca9da", "#8c78b4", "#d0bff0")[(col + row) % 3])
    panel((center - 7, y + 6, center + 7, y + 8.5), 1, "#b2aebe")
    if not compact:
        panel((screen_right - 5, y + 5.5, screen_right - 1, y + 9.5), 2, "#a094c2")

    if handset.keyboard:
        first_row = screen_bottom + 5
        if handset.keyboard == "trackpad":
            line([(x + 4, first_row + 9), (right - 4, first_row + 9)], "#8b8796")
            panel((center - 5, first_row - 0.5, center + 5, first_row + 7), 2, "#c8c0d0")
            for offset in (-22, -13, 13, 22):
                line([(center + offset - 2, first_row + 3), (center + offset + 2, first_row + 3)],
                     "#c7bccd", 1.5)
            first_row += 12
        layout = (10, 9, 8) if handset.keyboard == "passport" else (10, 9, 9, 5)
        last_row = bottom - (13 if handset.chin == "silver" else 6)
        pitch = (last_row - first_row) / len(layout)
        for row, count in enumerate(layout):
            row_top = first_row + row * pitch
            row_width = (chassis_width - 12) * (1 if row == 0 else .92)
            if handset.keyboard in ("frets", "passport") and row:
                line([(x + 5, row_top - 0.9), (right - 5, row_top - 0.9)], "#ac9fae")
            weights = [1] * count
            if count == 5:
                weights[2] = 4  # Space bar
            key_x = center - row_width / 2
            for weight in weights:
                key_width = row_width * weight / sum(weights)
                gap = 1.8 if handset.keyboard == "island" else 1.2
                key = (key_x + gap / 2, row_top, key_x + key_width - gap / 2, row_top + pitch - 1.6)
                panel(key, 1, "#d0c4dd" if compact else "#82758f")
                if handset.keyboard == "faceted" and not compact:
                    line([(key[0] + 1, key[3] - 1), (key[2] - 1, key[1] + 1)], "#b9a7cb")
                key_x += key_width
    elif handset.chin not in ("angular", "lip"):
        line([(center - 6, bottom - 8), (center + 6, bottom - 8)], "#978da6", 1.5)

    size = (ART_WIDTH // 2, ART_HEIGHT // 2) if compact else (ART_WIDTH, ART_HEIGHT)
    return image.resize(size, Image.Resampling.LANCZOS)


def main():
    assets = Path(__file__).with_name("assets") / "handsets"
    compact = assets / "compact"
    compact.mkdir(parents=True, exist_ok=True)
    for model, handset in MODELS.items():
        render(handset).save(assets / f"{model}.png", optimize=True)
        if model != "generic":
            render(handset, compact=True).save(compact / f"{model}.png", optimize=True)


if __name__ == "__main__":
    main()

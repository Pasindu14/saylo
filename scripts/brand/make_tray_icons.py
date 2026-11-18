"""Regenerate Saylo's tray icons from the Saylo mark.

Usage (from the repo root):
    python -I scripts/brand/make_tray_icons.py

Writes 64x64 PNGs into src-tauri/resources, matching the names tray.rs loads:
  tray_*.png        white glyph, for dark taskbars
  tray_*_dark.png   ink glyph, for light taskbars
  handy*.png, recording.png, transcribing.png   full-colour mark ("Colored" theme)
Each state adds a status dot: recording = red, transcribing = amber,
warning = yellow. App icons come from `bun tauri icon` instead.
"""

from pathlib import Path

from PIL import Image, ImageDraw

ROOT = Path(__file__).resolve().parents[2]
MARK = ROOT / "src" / "assets" / "brand" / "saylo-mark.png"  # from render-icons.ts
OUT = ROOT / "src-tauri" / "resources"

SIZE = 64
SS = 4  # supersample factor for smooth edges
WHITE = (255, 255, 255, 255)
INK = (26, 26, 26, 255)
DOTS = {
    "recording": (255, 59, 48, 255),
    "transcribing": (255, 159, 10, 255),
    "warning": (255, 212, 0, 255),
}


def mark_layer(mode: str) -> Image.Image:
    """The mark fitted into the canvas. 'color' keeps it as is; otherwise the
    orange bubble becomes a flat glyph and the waveform bars stay cut out."""
    src = Image.open(MARK).convert("RGBA")
    if mode != "color":
        fill = WHITE if mode == "white" else INK
        px = src.load()
        w, h = src.size
        for y in range(h):
            for x in range(w):
                r, g, b, a = px[x, y]
                is_orange = a > 0 and r > 180 and g < 170 and b < 120
                px[x, y] = (*fill[:3], a) if is_orange else (0, 0, 0, 0)
    big = SIZE * SS
    canvas = Image.new("RGBA", (big, big), (0, 0, 0, 0))
    inner = int(big * 0.92)
    scale = inner / max(src.size)
    src = src.resize((round(src.width * scale), round(src.height * scale)), Image.LANCZOS)
    canvas.paste(src, ((big - src.width) // 2, (big - src.height) // 2), src)
    return canvas


def with_dot(img: Image.Image, color) -> Image.Image:
    """Bottom-right status dot with a transparent ring so it reads on any bar."""
    big = img.size[0]
    r = int(big * 0.19)
    ring = int(big * 0.05)
    cx, cy = big - r - ring, big - r - ring
    hole = Image.new("L", img.size, 255)
    ImageDraw.Draw(hole).ellipse((cx - r - ring, cy - r - ring, cx + r + ring, cy + r + ring), fill=0)
    out = img.copy()
    out.putalpha(Image.composite(img.getchannel("A"), Image.new("L", img.size, 0), hole))
    ImageDraw.Draw(out).ellipse((cx - r, cy - r, cx + r, cy + r), fill=color)
    return out


def save(img: Image.Image, name: str) -> None:
    img.resize((SIZE, SIZE), Image.LANCZOS).save(OUT / name, optimize=True)
    print("wrote", name)


def main() -> None:
    for mode, suffix in (("white", ""), ("ink", "_dark")):
        base = mark_layer(mode)
        save(base, f"tray_idle{suffix}.png")
        save(with_dot(base, DOTS["recording"]), f"tray_recording{suffix}.png")
        save(with_dot(base, DOTS["transcribing"]), f"tray_transcribing{suffix}.png")
        save(with_dot(base, DOTS["warning"]), f"tray_idle_warning{suffix}.png")
    color = mark_layer("color")
    save(color, "handy.png")
    save(with_dot(color, DOTS["recording"]), "recording.png")
    save(with_dot(color, DOTS["transcribing"]), "transcribing.png")
    save(with_dot(color, DOTS["warning"]), "handy_warning.png")


if __name__ == "__main__":
    main()

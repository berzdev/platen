"""Synthetic flatbed scans: a near-white lid with photos or a document placed on the glass.

Everything is described in millimetres on the bed (216 x 297 mm, like a Canon LiDE 400) and
rendered at any dpi, so the same layout serves as a 75 dpi preview and as a full scan.
Ground truth corners are fractions of the bed, clockwise from the item's own top-left.

What a flatbed (CIS) really produces and what is simulated here:
* the lid: neutral near-white (~233), noise sigma ~0.7, darker columns at the far left/right;
  or a real empty-bed scan passed as `base` (upscaled, with fresh noise),
* a thin dark line along the paper edges that are lifted from the glass, darker on one side
  (the lamp shines from one direction),
* photos with white borders and rounded corners, glossy prints slightly darker at the edges,
* documents: white paper with text lines.
"""

from __future__ import annotations

from dataclasses import dataclass, field

import cv2
import numpy as np

BED_MM = (216.0, 297.0)
LID = 233.0


@dataclass
class Item:
    kind: str = "photo"  # photo | document
    center: tuple[float, float] = (108.0, 148.0)  # mm
    size: tuple[float, float] = (100.0, 150.0)  # mm (w, h) of the item, unrotated
    angle: float = 0.0  # degrees, positive = counter-clockwise on the bed (OpenCV convention)
    border: float = 0.0  # mm of white border (photos)
    seed: int = 0
    white: float = 247.0  # paper white level
    content: str = "random"  # random | dark | text | image
    radius: float = 0.0  # mm, rounded corners
    gloss: float = 0.0  # darkening at the print's edges (0.04 = 4 %)
    image: np.ndarray | None = None  # BGR content for content="image"

    def corners_mm(self) -> np.ndarray:
        w, h = self.size
        pts = np.array([[-w / 2, -h / 2], [w / 2, -h / 2], [w / 2, h / 2], [-w / 2, h / 2]])
        a = np.deg2rad(self.angle)
        # counter-clockwise on screen (y down): x' = x cos + y sin, y' = -x sin + y cos
        rot = np.array([[np.cos(a), np.sin(a)], [-np.sin(a), np.cos(a)]])
        return pts @ rot.T + np.array(self.center)

    def corners_frac(self) -> np.ndarray:
        return self.corners_mm() / np.array(BED_MM)


@dataclass
class Layout:
    items: list[Item] = field(default_factory=list)
    shadow: float = 0.22  # darkening of the thin edge shadow
    seed: int = 0


def _fractal(rng, w: int, h: int, octaves: int = 5) -> np.ndarray:
    acc = np.zeros((h, w), np.float32)
    amp, tot = 1.0, 0.0
    for o in range(octaves):
        n = 3 * 2**o
        low = rng.normal(0, 1, (max(2, int(n * h / max(w, 1))) + 1, n + 1)).astype(np.float32)
        acc += amp * cv2.resize(low, (w, h), interpolation=cv2.INTER_CUBIC)
        tot += amp
        amp *= 0.55
    return acc / tot


def _photo(rng, w: int, h: int, dpi: float) -> np.ndarray:
    """A 'landscape' photo: sky gradient, fractal hills, a few blobs, film grain."""
    yy = np.linspace(0, 1, h, dtype=np.float32)[:, None]
    sky_top = rng.uniform(120, 240, 3).astype(np.float32)
    sky_bot = rng.uniform(150, 255, 3).astype(np.float32)
    img = sky_top[None, None, :] * (1 - yy[..., None]) + sky_bot[None, None, :] * yy[..., None]
    img = np.broadcast_to(img, (h, w, 3)).copy()
    horizon = 0.35 + 0.3 * rng.random() + 0.12 * _fractal(rng, w, 1, 4)[0]
    ground = rng.uniform(20, 160, 3).astype(np.float32)
    tex = _fractal(rng, w, h, 6)[..., None] * 45
    below = (yy > horizon[None, :])[..., None]
    img = np.where(below, ground[None, None, :] + tex, img + tex * 0.3)
    for _ in range(int(rng.integers(3, 9))):
        c = (int(rng.integers(0, w)), int(rng.integers(int(h * 0.3), h)))
        ax = (int(rng.integers(max(2, w // 40), max(3, w // 8))), int(rng.integers(max(2, h // 30), max(3, h // 6))))
        cv2.ellipse(img, c, ax, float(rng.uniform(0, 180)), 0, 360, tuple(float(v) for v in rng.uniform(0, 255, 3)), -1)
    img = cv2.GaussianBlur(img, (0, 0), max(0.5, dpi / 200))
    img += rng.normal(0, 4, img.shape).astype(np.float32)
    return img


def _text(item: Item, rng, w: int, h: int, dpi: float) -> np.ndarray:
    img = np.full((h, w, 3), item.white, np.float32)
    lh = max(2, int(round(dpi * 0.11)))  # ~ 3 mm line pitch
    margin = int(0.1 * w)
    y = int(0.08 * h)
    while y < h - int(0.08 * h):
        x = margin
        while x < w - margin:
            word = int(rng.integers(lh * 2, lh * 7))
            if x + word > w - margin:
                break
            cv2.rectangle(img, (x, y), (x + word, y + max(1, int(lh * 0.55))), (35, 35, 35), -1)
            x += word + int(lh * 0.8)
        y += lh * 2 if rng.random() > 0.08 else lh * 4
    cv2.circle(img, (int(0.82 * w), int(0.06 * h)), max(2, int(0.04 * w)), (40, 90, 200), -1)
    return img


def _content(item: Item, w: int, h: int, dpi: float) -> np.ndarray:
    rng = np.random.default_rng(item.seed)
    if item.kind == "document" or item.content == "text":
        return _text(item, rng, w, h, dpi)
    if item.content == "dark":
        base = np.full((h, w, 3), 40.0, np.float32) + rng.normal(0, 4, (h, w, 3)).astype(np.float32)
    elif item.content == "image" and item.image is not None:
        src = item.image
        # crop the source to the print's aspect, then scale
        sh, sw = src.shape[:2]
        ar = w / float(h)
        if sw / float(sh) > ar:
            cw = int(sh * ar)
            x0 = int(rng.integers(0, max(1, sw - cw)))
            src = src[:, x0 : x0 + cw]
        else:
            ch = int(sw / ar)
            y0 = int(rng.integers(0, max(1, sh - ch)))
            src = src[y0 : y0 + ch]
        base = cv2.resize(src, (w, h), interpolation=cv2.INTER_AREA).astype(np.float32)
        base += rng.normal(0, 2.5, base.shape).astype(np.float32)
    else:
        base = _photo(rng, w, h, dpi)
    b = int(round(item.border / 25.4 * dpi))
    if b > 0:
        out = np.full((h, w, 3), item.white, np.float32)
        out += rng.normal(0, 1.0, out.shape).astype(np.float32)  # paper texture
        out[b : h - b, b : w - b] = base[b : h - b, b : w - b]
        base = out
    if item.gloss:
        # glossy prints curl slightly: their edges are a few % darker
        d = np.minimum.outer(np.minimum(np.arange(h), np.arange(h)[::-1]), np.minimum(np.arange(w), np.arange(w)[::-1]))
        fall = np.exp(-d.astype(np.float32) / max(1.0, dpi * 3 / 25.4))
        base *= (1 - item.gloss * fall)[..., None]
    return base


def _item_mask(item: Item, w: int, h: int, dpi: float, ss: int = 4) -> np.ndarray:
    """Anti-aliased alpha of the (rounded) item rectangle, float32 0..1."""
    r = int(round(item.radius / 25.4 * dpi * ss))
    m = np.zeros((h * ss, w * ss), np.uint8)
    if r > 0:
        cv2.rectangle(m, (r, 0), (w * ss - 1 - r, h * ss - 1), 255, -1)
        cv2.rectangle(m, (0, r), (w * ss - 1, h * ss - 1 - r), 255, -1)
        for cx, cy in ((r, r), (w * ss - 1 - r, r), (r, h * ss - 1 - r), (w * ss - 1 - r, h * ss - 1 - r)):
            cv2.circle(m, (cx, cy), r, 255, -1)
    else:
        m[:] = 255
    return cv2.resize(m, (w, h), interpolation=cv2.INTER_AREA).astype(np.float32) / 255.0


def bed_from(base: np.ndarray, dpi: float, area_mm=None, noise: float = 0.7, seed: int = 0) -> np.ndarray:
    """A real empty-bed scan (any dpi, whole bed) resampled to `dpi` / `area_mm`, with fresh noise."""
    x0, y0, x1, y1 = area_mm or (0.0, 0.0, *BED_MM)
    bh, bw = base.shape[:2]
    px = dpi / 25.4
    W, H = int(round((x1 - x0) * px)), int(round((y1 - y0) * px))
    sx, sy = bw / BED_MM[0], bh / BED_MM[1]  # base px per mm
    m = np.array([[1 / px * sx, 0, x0 * sx], [0, 1 / px * sy, y0 * sy]], np.float64)
    out = cv2.warpAffine(base, m, (W, H), flags=cv2.INTER_CUBIC | cv2.WARP_INVERSE_MAP, borderMode=cv2.BORDER_REPLICATE)
    out = out.astype(np.float32)
    if noise:
        out += np.random.default_rng(seed).normal(0, noise, out.shape).astype(np.float32)
    return out


def render(layout: Layout, dpi: float = 75, noise: float = 0.7, area_mm=None, base: np.ndarray | None = None) -> np.ndarray:
    """Render the bed (or `area_mm` = (x0, y0, x1, y1)) at `dpi`. Returns BGR uint8.

    base: a real scan of the empty bed (whole bed, any dpi) to use as the lid.
    """
    x0, y0, x1, y1 = area_mm or (0.0, 0.0, *BED_MM)
    px = dpi / 25.4
    W, H = int(round((x1 - x0) * px)), int(round((y1 - y0) * px))
    rng = np.random.default_rng(layout.seed)
    if base is not None:
        bed = bed_from(base, dpi, area_mm, noise=0.0)
    else:
        # lid: neutral near-white, CIS column fall-off at the far left/right of the bed
        xs = (np.arange(W) / px + x0) / BED_MM[0]
        colprof = -8.0 * np.exp(-xs / 0.006) - 6.0 * np.exp(-(1 - xs) / 0.006)
        bed = np.empty((H, W, 3), np.float32)
        bed[:] = LID
        bed += colprof[None, :, None]
        bed[..., 0] -= 3.0  # lid is very slightly warm (B < G < R)
        bed[..., 2] += 1.0
    shadow = np.zeros((H, W), np.float32)
    for it in layout.items:
        iw, ih = max(2, int(round(it.size[0] * px))), max(2, int(round(it.size[1] * px)))
        content = _content(it, iw, ih, dpi)
        src = np.array([[0, 0], [iw, 0], [iw, ih], [0, ih]], np.float32)
        dst = ((it.corners_mm() - np.array([x0, y0])) * px).astype(np.float32)
        m = cv2.getPerspectiveTransform(src, dst)
        warped = cv2.warpPerspective(content, m, (W, H), flags=cv2.INTER_LINEAR)
        alpha = cv2.warpPerspective(_item_mask(it, iw, ih, dpi), m, (W, H), flags=cv2.INTER_LINEAR)
        # the lifted paper edge casts a thin shadow: ~0.4 mm wide, strongest below the item
        # (lamp from above in scan direction), weaker to the sides
        off = max(1, int(round(0.4 * px)))
        sh = np.zeros_like(alpha)
        sh[off:, :] = alpha[:-off, :]
        ring = cv2.dilate(alpha, np.ones((3, 3), np.uint8)) if dpi < 150 else cv2.dilate(alpha, np.ones((max(3, off) | 1,) * 2, np.uint8))
        shadow = np.maximum(shadow, np.clip(sh - alpha, 0, 1))
        shadow = np.maximum(shadow, 0.35 * np.clip(ring - alpha, 0, 1))
        bed = bed * (1 - alpha[..., None]) + warped * alpha[..., None]
    bed *= (1 - layout.shadow * shadow)[..., None]
    bed += rng.normal(0, noise, bed.shape).astype(np.float32)
    return np.clip(bed, 0, 255).astype(np.uint8)


def random_photos(seed: int, n: int = 3, white_borders: bool = True, avoid_mm=(), images=None, margin: float = -5.0) -> Layout:
    """`n` photos at random places/angles (may touch each other or the edge, never overlap).

    avoid_mm: rectangles (x0, y0, x1, y1) in mm that must stay free (e.g. sticky notes of a real
    background). images: optional list of BGR images used as photo content. margin: minimum
    distance (mm) from the bed edges (negative: may stick out, i.e. be cut).
    """
    rng = np.random.default_rng(seed)
    items: list[Item] = []
    sizes = [(89, 127), (102, 152), (90, 90), (127, 89), (152, 102), (60, 85), (89, 89)]
    tries = 0
    while len(items) < n and tries < 600:
        tries += 1
        w, h = sizes[int(rng.integers(0, len(sizes)))]
        border = float(rng.choice([0, 0, 5, 6, 8])) if white_borders else 0.0
        it = Item(
            "photo",
            (float(rng.uniform(30, 186)), float(rng.uniform(30, 267))),
            (float(w), float(h)),
            float(rng.uniform(-15, 15)),
            border=border,
            seed=int(rng.integers(0, 1 << 30)),
            radius=float(rng.choice([0, 0, 2, 3.5])),
            gloss=float(rng.choice([0, 0.03, 0.06])),
            white=float(rng.uniform(240, 252)),
        )
        if images:
            it.content, it.image = "image", images[int(rng.integers(0, len(images)))]
        c = it.corners_mm()
        if c[:, 0].min() < margin or c[:, 1].min() < margin or c[:, 0].max() > BED_MM[0] - margin or c[:, 1].max() > BED_MM[1] - margin:
            continue
        if any(_overlap(it, o) for o in items):
            continue
        if any(_overlap_rect(it, r) for r in avoid_mm):
            continue
        items.append(it)
    return Layout(items, seed=seed)


def _overlap(a: Item, b: Item) -> bool:
    ca, cb = a.corners_mm().astype(np.float32), b.corners_mm().astype(np.float32)
    inter, _ = cv2.intersectConvexConvex(ca, cb)
    return inter > 1.0


def _overlap_rect(a: Item, r) -> bool:
    x0, y0, x1, y1 = r
    cb = np.array([[x0, y0], [x1, y0], [x1, y1], [x0, y1]], np.float32)
    inter, _ = cv2.intersectConvexConvex(a.corners_mm().astype(np.float32), cb)
    return inter > 1.0


def iou(qa, qb, shape=(400, 300)) -> float:
    """IoU of two quadrilaterals given as fractions."""
    h, w = shape
    ma = np.zeros(shape, np.uint8)
    mb = np.zeros(shape, np.uint8)
    cv2.fillPoly(ma, [np.round(np.asarray(qa) * [w, h]).astype(np.int32)], 1)
    cv2.fillPoly(mb, [np.round(np.asarray(qb) * [w, h]).astype(np.int32)], 1)
    u = np.logical_or(ma, mb).sum()
    return float(np.logical_and(ma, mb).sum() / u) if u else 0.0


def max_corner_error_mm(found, truth) -> float:
    """Largest distance (mm) between matching corners, best over the 4 cyclic orders."""
    f = np.asarray(found, np.float64) * BED_MM
    t = np.asarray(truth, np.float64) * BED_MM
    return min(float(np.linalg.norm(np.roll(f, k, axis=0) - t, axis=1).max()) for k in range(4))

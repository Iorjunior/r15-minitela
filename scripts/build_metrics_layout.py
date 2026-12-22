#!/usr/bin/env python3
"""Build a clean-room 1-page Texture.acf and preview.png for r15-minitela."""

from __future__ import annotations

import argparse
from dataclasses import dataclass
import json
import os
from pathlib import Path
import shutil
import struct
import subprocess
import sys
import tempfile
import zipfile

from PIL import Image, ImageDraw, ImageFont

REPO_ROOT = Path(__file__).resolve().parent.parent
DEFAULT_OUTPUT_DIR = REPO_ROOT / "assets"

SCREEN_WIDTH = 240
SCREEN_HEIGHT = 240
BAR_WIDTH = 208
BAR_HEIGHT = 14
BAR_CORNER_RADIUS = 3
BAR_LEFT = 16
VAL_BOX_LEFT = 96
VAL_BOX_WIDTH = 128
VAL_BOX_HEIGHT = 22
ROW_TOPS = (18, 72, 126, 180)

RESOURCE_PREFIX = "/project/67004c7703ad6966e4fe0d13/resources"
FONT_ASSET_NAME = "Inconsolata-15-bold-null-full-Portuguese.png"
LAYOUT_SIGNATURE_REG = 2005
LAYOUT_SIGNATURE_CURRENT = 0x50534D02  # 1347636482 ("PSM\x02")
LAYOUT_SIGNATURE_BYTES = struct.pack("<I", LAYOUT_SIGNATURE_CURRENT)
MIN_COMPILED_PAGE_BYTES = 2000

TRACK_COLOR_RGB = (30, 41, 59)
TRACK_COLOR_RGBA = (30, 41, 59, 255)
TRACK_COLOR_CSS = "rgba(30,41,59,1)"
BG_COLOR_RGBA = (0, 0, 0, 255)
LABEL_COLOR_RGBA = (203, 213, 225, 255)
VALUE_COLOR_RGBA = (255, 255, 255, 255)

COMPILER_TIMEOUT_SECONDS = 60


@dataclass(frozen=True)
class MetricSpec:
    """Definition of a single Page 1 metric row."""

    key: str
    title: str
    label: str
    color: tuple[int, int, int]
    bar_tag: str
    bar_reg: int
    text_tag: str
    text_reg: int
    sample_percent: int
    sample_text: str

    @property
    def color_rgba(self) -> tuple[int, int, int, int]:
        return (*self.color, 255)

    @property
    def color_css(self) -> str:
        return f"rgba({self.color[0]},{self.color[1]},{self.color[2]},1)"


METRICS: tuple[MetricSpec, ...] = (
    MetricSpec(
        key="cpu",
        title="Cpu",
        label="CPU",
        color=(56, 189, 248),
        bar_tag="MoveTrigger",
        bar_reg=2000,
        text_tag="notification1Sender",
        text_reg=1140,
        sample_percent=42,
        sample_text="42%",
    ),
    MetricSpec(
        key="ram",
        title="Ram",
        label="RAM",
        color=(167, 139, 250),
        bar_tag="MoveX",
        bar_reg=2001,
        text_tag="notification_1_content",
        text_reg=1141,
        sample_percent=68,
        sample_text="68%",
    ),
    MetricSpec(
        key="net",
        title="Net",
        label="NET",
        color=(52, 211, 153),
        bar_tag="MoveY",
        bar_reg=2002,
        text_tag="Wifi_SSID",
        text_reg=1083,
        sample_percent=58,
        sample_text="12.4M",
    ),
    MetricSpec(
        key="disk",
        title="Disk",
        label="DISK",
        color=(251, 191, 36),
        bar_tag="MessageBackground1",
        bar_reg=2025,
        text_tag="BT_Name",
        text_reg=1085,
        sample_percent=74,
        sample_text="74%",
    ),
)


def load_ui_font(size: int) -> ImageFont.FreeTypeFont | ImageFont.ImageFont:
    """Load a crisp bold monospace/sans TTF font with safe fallbacks."""
    windir = Path(os.environ.get("WINDIR", r"C:\Windows"))
    candidates = (
        windir / "Fonts" / "consolab.ttf",
        windir / "Fonts" / "segoeuib.ttf",
    )
    for font_path in candidates:
        if font_path.is_file():
            return ImageFont.truetype(str(font_path), size=size)
    return ImageFont.load_default()


def resolve_compiler_paths(compiler_dir: str | None) -> tuple[Path, Path, Path]:
    """Locate Gen directory, compiler executable, and stock file.zip template."""
    raw_dir = compiler_dir or os.environ.get("MINITELA_COMPILER_DIR")
    if not raw_dir:
        raise FileNotFoundError(
            "Compiler directory not specified. Pass --compiler-dir <path> or set the "
            "MINITELA_COMPILER_DIR environment variable pointing to the folder containing "
            "Gen/AHMISimGenDemo_og.exe and file.zip."
        )

    base = Path(raw_dir)
    gen_dir = base / "Gen"
    exe_path = gen_dir / "AHMISimGenDemo_og.exe"
    zip_candidates = (base / "file.zip", base / "Zip" / "file.zip")
    zip_path = next((p for p in zip_candidates if p.is_file()), None)

    if not exe_path.is_file() or zip_path is None:
        raise FileNotFoundError(
            f"Invalid compiler directory '{base}': "
            f"exe_found={exe_path.is_file()} ({exe_path}), "
            f"zip_found={zip_path is not None} (checked file.zip and Zip/file.zip). "
            "Pass a valid --compiler-dir or set MINITELA_COMPILER_DIR."
        )

    return gen_dir, exe_path, zip_path


def extract_clean_room_template(stock_zip: Path, extracted_dir: Path) -> None:
    """Extract only data.json and the open-source Inconsolata bitmap font."""
    required_files = ("data.json", FONT_ASSET_NAME)
    with zipfile.ZipFile(stock_zip, "r") as zf:
        members_by_name = {Path(name).name: name for name in zf.namelist() if not name.endswith("/")}
        for filename in required_files:
            member_name = members_by_name.get(filename)
            if member_name is None:
                raise FileNotFoundError(
                    f"Required clean-room template file '{filename}' missing from {stock_zip}"
                )
            target_path = extracted_dir / filename
            with zf.open(member_name, "r") as src, target_path.open("wb") as dst:
                shutil.copyfileobj(src, dst)


def render_rounded_bar_texture(
    fill_rgba: tuple[int, int, int, int],
    corner_bg_rgba: tuple[int, int, int, int],
) -> Image.Image:
    """Render a 208x14 rounded progress bar texture."""
    img = Image.new("RGBA", (BAR_WIDTH, BAR_HEIGHT), corner_bg_rgba)
    draw = ImageDraw.Draw(img)
    draw.rounded_rectangle(
        (0, 0, BAR_WIDTH - 1, BAR_HEIGHT - 1),
        radius=BAR_CORNER_RADIUS,
        fill=fill_rgba,
    )
    return img


def render_background_image() -> Image.Image:
    """Render the static 240x240 pure-black Page 1 background with labels and accents."""
    bg = Image.new("RGBA", (SCREEN_WIDTH, SCREEN_HEIGHT), BG_COLOR_RGBA)
    draw = ImageDraw.Draw(bg)
    label_font = load_ui_font(16)

    for row_y, metric in zip(ROW_TOPS, METRICS):
        draw.rounded_rectangle(
            (16, row_y + 2, 19, row_y + 15),
            radius=1,
            fill=metric.color_rgba,
        )
        draw.text((26, row_y), metric.label, font=label_font, fill=LABEL_COLOR_RGBA)

    return bg


def generate_textures(extracted_dir: Path) -> tuple[Image.Image, Image.Image, dict[str, Image.Image]]:
    """Generate and write all Page 1 image textures into the extracted project folder."""
    bg_img = render_background_image()
    bg_img.save(extracted_dir / "r-0-0.png", "PNG")

    bar_bg_img = render_rounded_bar_texture(TRACK_COLOR_RGBA, BG_COLOR_RGBA)
    bar_bg_img.save(extracted_dir / "bar_bg.png", "PNG")

    bar_fg_images: dict[str, Image.Image] = {}
    for metric in METRICS:
        fg_img = render_rounded_bar_texture(metric.color_rgba, BG_COLOR_RGBA)
        fg_img.save(extracted_dir / f"bar_fg_{metric.key}.png", "PNG")
        bar_fg_images[metric.key] = fg_img

    val_bg = Image.new("RGBA", (VAL_BOX_WIDTH, VAL_BOX_HEIGHT), (0, 0, 0, 0))
    val_bg.save(extracted_dir / "r-0-val-bg.png", "PNG")

    return bg_img, bar_bg_img, bar_fg_images


def _default_transforms() -> dict[str, int]:
    return {
        "rotateX": 0,
        "rotateY": 0,
        "rotateRadius": 0,
        "scaleCenterX": 0,
        "scaleCenterY": 0,
        "scaleX": 1,
        "scaleY": 1,
        "projectX": 0,
        "projectY": 0,
    }


def build_progress_widget(index: int, row_y: int, metric: MetricSpec) -> dict:
    """Create a MyProgress widget definition for a metric bar."""
    bar_top = row_y + 24
    info = {
        "width": BAR_WIDTH,
        "height": BAR_HEIGHT,
        "left": BAR_LEFT,
        "top": bar_top,
        "absoluteLeft": BAR_LEFT,
        "absoluteTop": bar_top,
        "arrange": "horizontal",
        "direction": "right",
        "progressModeId": 0,
        "minValue": 0,
        "maxValue": 100,
        "cursor": False,
        "isGlobalTrigger": False,
        "thresholdModeId": 0,
        "threshold1": 50,
        "threshold2": 80,
        **_default_transforms(),
    }
    return {
        "id": f"0.0.0.{index * 2}",
        "wId": 1,
        "zIndex": index * 2 + 1,
        "type": "widget",
        "subType": "MyProgress",
        "name": f"{metric.title}Bar",
        "tag": metric.bar_tag,
        "$$hashKey": f"object:{9100 + index * 2}",
        "info": info,
        "texList": [
            {
                "name": "bg",
                "currentSliceIdx": 0,
                "slices": [
                    {
                        "color": TRACK_COLOR_CSS,
                        "imgSrc": f"{RESOURCE_PREFIX}/bar_bg.png",
                        "originSrc": f"{RESOURCE_PREFIX}/bar_bg.png",
                        "onlyColor": False,
                    }
                ],
            },
            {
                "name": "fg",
                "currentSliceIdx": 0,
                "slices": [
                    {
                        "color": metric.color_css,
                        "imgSrc": f"{RESOURCE_PREFIX}/bar_fg_{metric.key}.png",
                        "originSrc": f"{RESOURCE_PREFIX}/bar_fg_{metric.key}.png",
                        "onlyColor": False,
                    }
                ],
            },
        ],
    }


def build_text_widget(index: int, row_y: int, metric: MetricSpec) -> dict:
    """Create a right-aligned MyTextInput widget definition for a metric value."""
    val_top = row_y - 2
    info = {
        "width": VAL_BOX_WIDTH,
        "height": VAL_BOX_HEIGHT,
        "left": VAL_BOX_LEFT,
        "top": val_top,
        "absoluteLeft": VAL_BOX_LEFT,
        "absoluteTop": val_top,
        "originX": "center",
        "originY": "center",
        "arrange": "horizontal",
        "verticalAlign": "middle",
        "align": "right",
        "text": "0%",
        "fontName": "Text",
        "fontFamily": "Inconsolata",
        "fontSize": 15,
        "fontColor": "rgba(255,255,255,1)",
        "fontBold": "bold",
        "fontItalic": "",
        "fontUnderline": None,
        "cSet": "New style 7",
        "enableSpacing": True,
        "scrollEnabled": 0,
        "scrollDirection": 0,
        "scrollMode": 1,
        "mode": "0",
        "fontRange": "Portuguese",
        "spacing": -8,
        "halfSpacing": -8,
        "lineSpacing": 0,
        "alphaType": 0,
        "fullFont": True,
        **_default_transforms(),
    }
    return {
        "id": f"0.0.0.{index * 2 + 1}",
        "wId": 4,
        "zIndex": index * 2 + 2,
        "type": "widget",
        "subType": "MyTextInput",
        "name": f"{metric.title}Val",
        "tag": metric.text_tag,
        "$$hashKey": f"object:{9100 + index * 2 + 1}",
        "info": info,
        "originFont": {
            "src": f"\\{FONT_ASSET_NAME}",
            "w": 15,
            "h": 15,
            "paddingX": 3,
            "paddingY": 3,
            "W": 21,
            "H": 21,
            "fontRange": "Portuguese",
            "alphaType": 0,
            "paddingRatio": 1.3,
        },
        "texList": [
            {
                "name": "\u6587\u672c\u6846",
                "showName": {"en": "Textbox", "zh": "\u6587\u672c\u6846"},
                "currentSliceIdx": 0,
                "slices": [
                    {
                        "color": "rgba(0,0,0,0)",
                        "imgSrc": f"{RESOURCE_PREFIX}/r-0-val-bg.png",
                        "name": {
                            "en": "Textbox background",
                            "zh": "\u6587\u672c\u6846\u80cc\u666f",
                        },
                        "originSrc": f"{RESOURCE_PREFIX}/r-0-val-bg.png",
                        "onlyColor": True,
                    }
                ],
            }
        ],
    }


def _resource_entry_matches(entry: object, present_files: set[str]) -> bool:
    """Return True if a resourceList entry refers to a file present in extracted_dir."""
    if not isinstance(entry, dict):
        return False
    for key in ("id", "src", "originSrc"):
        val = entry.get(key)
        if isinstance(val, str) and val and Path(val).name in present_files:
            return True
    return False


def patch_data_json(data_path: Path, extracted_dir: Path) -> None:
    """Patch data.json into a clean-room 1-page Page 1 metrics layout with signature."""
    with data_path.open("r", encoding="utf-8", errors="replace") as f:
        data = json.load(f)

    if not data.get("pageList"):
        raise RuntimeError("data.json has an empty or missing pageList")

    # GC9002 compiler treats the trailing `sysPageNum` pages in pageList as reserved system pages
    # and skips compiling widgets on indices >= len(pageList) - sysPageNum. Preserve `sysPageNum`
    # empty clean-room trailing pages so page 0's widgets and font atlas are always compiled.
    sys_page_num = max(0, int(data.get("sysPageNum", 3)))
    p0_template = data["pageList"][0]
    trailing_sys_pages: list[dict] = []
    for idx in range(1, sys_page_num + 1):
        trailing_sys_pages.append(
            {
                "id": str(idx),
                "type": "MyPage",
                "name": f"SysPage{idx}",
                "backgroundImage": f"{RESOURCE_PREFIX}/r-0-0.png",
                "backgroundColor": "rgba(0,0,0,1)",
                "actions": [],
                "originActions": [],
                "transition": p0_template.get(
                    "transition",
                    {"name": "NO_TRANSITION", "show": "\u65e0\u52a8\u753b", "duration": 1000},
                ),
                "canvasList": [],
                "linkedAllWidgets": [],
            }
        )
    data["pageList"] = [p0_template, *trailing_sys_pages]

    # Prune resourceList entries pointing to excluded stock PNGs/GIFs.
    if isinstance(data.get("resourceList"), list):
        present_files = {p.name for p in extracted_dir.iterdir() if p.is_file()}
        data["resourceList"] = [
            entry for entry in data["resourceList"] if _resource_entry_matches(entry, present_files)
        ]

    found_msg_bg = False
    found_signature_tag = False
    for tag in data.get("tagList", []):
        if tag.get("name") == "MessageBackground1" or tag.get("indexOfRegister") == 2025:
            tag["initValue"] = 0
            found_msg_bg = True
        if tag.get("indexOfRegister") == LAYOUT_SIGNATURE_REG:
            tag["initValue"] = LAYOUT_SIGNATURE_CURRENT
            found_signature_tag = True

    if not found_msg_bg:
        raise RuntimeError("Expected tag 'MessageBackground1' (reg 2025) not found in tagList")
    if not found_signature_tag:
        raise RuntimeError(
            f"Expected signature tag 'whatsapp_logo' (reg {LAYOUT_SIGNATURE_REG}) not found in tagList"
        )

    p0 = data["pageList"][0]
    p0["backgroundColor"] = "rgba(0,0,0,1)"
    p0["backgroundImage"] = f"{RESOURCE_PREFIX}/r-0-0.png"
    p0["actions"] = []
    p0["originActions"] = []

    widget_list: list[dict] = []
    for i, (row_y, metric) in enumerate(zip(ROW_TOPS, METRICS)):
        widget_list.append(build_progress_widget(i, row_y, metric))
        widget_list.append(build_text_widget(i, row_y, metric))

    p0["canvasList"] = [
        {
            "id": "0.0",
            "type": "MyLayer",
            "name": "MetricsLayer",
            "refID": "",
            "tag": "",
            "zIndex": 0,
            "animations": [],
            "transition": {
                "name": "NO_TRANSITION",
                "show": "\u65e0\u52a8\u753b",
                "duration": 1000,
            },
            "w": SCREEN_WIDTH,
            "h": SCREEN_HEIGHT,
            "x": 0,
            "y": 0,
            **_default_transforms(),
            "curSubCanvasIdx": 0,
            "subCanvasList": [
                {
                    "id": "0.0.0",
                    "type": "MySubLayer",
                    "name": "MetricsView",
                    "backgroundImage": "",
                    "backgroundColor": "rgba(0,0,0,0)",
                    "info": {
                        "showScrollBar": False,
                        "scrollBarBgColor": "#E0E0DF",
                        "scrollBarFrontColor": "#4D4D4D",
                        "propagation": "1",
                    },
                    "widgetList": widget_list,
                }
            ],
        }
    ]

    with data_path.open("w", encoding="utf-8") as f:
        json.dump(data, f, indent=2, ensure_ascii=False)


def render_preview(
    output_path: Path,
    bg_img: Image.Image,
    bar_bg_img: Image.Image,
    bar_fg_images: dict[str, Image.Image],
) -> None:
    """Render a 240x240 preview mockup showing sample live metric values."""
    preview = bg_img.copy()
    draw = ImageDraw.Draw(preview)
    val_font = load_ui_font(15)

    for row_y, metric in zip(ROW_TOPS, METRICS):
        bar_y = row_y + 24
        preview.paste(bar_bg_img, (BAR_LEFT, bar_y), bar_bg_img)

        fill_px = max(0, min(BAR_WIDTH, int(round(BAR_WIDTH * (metric.sample_percent / 100.0)))))
        if fill_px > 0:
            fg_crop = bar_fg_images[metric.key].crop((0, 0, fill_px, BAR_HEIGHT))
            preview.paste(fg_crop, (BAR_LEFT, bar_y), fg_crop)

        right_x = VAL_BOX_LEFT + VAL_BOX_WIDTH
        center_y = (row_y - 2) + (VAL_BOX_HEIGHT // 2)
        draw.text(
            (right_x, center_y),
            metric.sample_text,
            font=val_font,
            fill=VALUE_COLOR_RGBA,
            anchor="rm",
        )

    output_path.parent.mkdir(parents=True, exist_ok=True)
    preview.convert("RGB").save(output_path, "PNG")


def _clean_gen_json_dir(gen_dir: Path) -> None:
    """Remove stale files from <gen_dir>/json before invoking the compiler."""
    json_dir = gen_dir / "json"
    if not json_dir.exists():
        return
    for entry in json_dir.iterdir():
        if entry.is_file() or entry.is_symlink():
            try:
                entry.unlink()
            except OSError as exc:
                print(f"[WARN] Could not remove stale compiler file {entry}: {exc}", file=sys.stderr)
                raise RuntimeError(f"Failed to clean compiler json dir ({entry}): {exc}") from exc


def _validate_compiler_output(stdout: str, stderr: str) -> None:
    """Verify the GC9002 compiler produced zero page 0 errors or animation warnings."""
    combined = "\n".join(part for part in (stdout, stderr) if part)
    lines = combined.splitlines()
    page0_errors: list[str] = []
    in_page0 = False

    for line in lines:
        lower = line.lower()
        if "error when parsing subcanavas animation" in lower:
            page0_errors.append(line.strip())
            continue

        if lower.startswith("size of cfgstring") or "start writing texture" in lower:
            in_page0 = False
            continue

        if "page" in lower:
            if "reading page 0" in lower or "page 0" in lower or "page[0]" in lower or "page0" in lower:
                in_page0 = True
            elif any(f"page {idx}" in lower or f"page[{idx}]" in lower for idx in range(1, 16)):
                in_page0 = False

        if in_page0 and ("error" in lower or "warn" in lower or "fail" in lower):
            page0_errors.append(line.strip())

    if page0_errors:
        raise RuntimeError(
            "Compiler reported page 0 issues:\n" + "\n".join(f"  - {err}" for err in page0_errors)
        )

    required_assets = (
        "r-0-0.png",
        "bar_bg.png",
        "bar_fg_cpu.png",
        "bar_fg_ram.png",
        "bar_fg_net.png",
        "bar_fg_disk.png",
        "r-0-val-bg.png",
        FONT_ASSET_NAME,
    )
    missing_assets = [asset for asset in required_assets if asset not in combined]
    if missing_assets:
        raise RuntimeError(
            "Compiler output is missing expected Page 0 assets (widgets may have been stripped): "
            + ", ".join(missing_assets)
        )

    page_size_ok = False
    for line in lines:
        if "the size of maxium page :" in line:
            raw_size = line.split(":")[-1].strip()
            if raw_size.isdigit() and int(raw_size) >= MIN_COMPILED_PAGE_BYTES:
                page_size_ok = True
                break
    if not page_size_ok:
        raise RuntimeError(
            f"Compiled Page 0 size is below expected minimum ({MIN_COMPILED_PAGE_BYTES} bytes); "
            "widgets were likely not compiled."
        )


def _verify_acf_signature(acf_path: Path) -> None:
    """Verify the compiled Texture.acf contains the 4-byte LE layout signature."""
    payload = acf_path.read_bytes()
    if LAYOUT_SIGNATURE_BYTES not in payload:
        raise RuntimeError(
            f"Compiled {acf_path} is missing expected LE layout signature "
            f"{LAYOUT_SIGNATURE_BYTES.hex().upper()} (0x{LAYOUT_SIGNATURE_CURRENT:08X})"
        )


def build_layout(output_dir: Path, compiler_dir: str | None) -> tuple[Path, Path]:
    """Build clean-room 1-page layout, render preview.png, and compile Texture.acf."""
    gen_dir, exe_path, stock_zip = resolve_compiler_paths(compiler_dir)
    output_dir.mkdir(parents=True, exist_ok=True)
    preview_path = output_dir / "preview.png"
    target_acf = output_dir / "Texture.acf"

    print(f"[1/5] Using compiler: {exe_path}")
    print(f"[1/5] Using template: {stock_zip}")

    with tempfile.TemporaryDirectory(prefix="r15_minitela_layout_") as tmp_str:
        tmp_dir = Path(tmp_str)
        extracted_dir = tmp_dir / "extracted"
        acf_out_dir = tmp_dir / "acf_out"
        patched_zip = tmp_dir / "metrics_page1.zip"
        extracted_dir.mkdir(parents=True, exist_ok=True)
        acf_out_dir.mkdir(parents=True, exist_ok=True)

        extract_clean_room_template(stock_zip, extracted_dir)

        print("[2/5] Rendering 240x240 Page 1 background and bar textures...")
        bg_img, bar_bg_img, bar_fg_images = generate_textures(extracted_dir)
        render_preview(preview_path, bg_img, bar_bg_img, bar_fg_images)
        print(f"      Preview saved: {preview_path}")

        print("[3/5] Patching data.json (clean-room 1-page + signature tagList)...")
        patch_data_json(extracted_dir / "data.json", extracted_dir)

        with zipfile.ZipFile(patched_zip, "w", compression=zipfile.ZIP_DEFLATED) as zf:
            for file_path in sorted(extracted_dir.rglob("*")):
                if file_path.is_file():
                    zf.write(file_path, file_path.relative_to(extracted_dir))

        print("[4/5] Cleaning compiler json directory and compiling ACF...")
        _clean_gen_json_dir(gen_dir)

        cmd = [
            str(exe_path),
            "-f",
            str(patched_zip),
            "-m",
            "2",
            "-c",
            "0",
            "-e",
            "0",
            "-d",
            "1",
            "-o",
            str(acf_out_dir),
        ]
        try:
            proc = subprocess.run(
                cmd,
                cwd=str(gen_dir),
                input="13\n",
                capture_output=True,
                text=True,
                timeout=COMPILER_TIMEOUT_SECONDS,
                check=False,
            )
        except subprocess.TimeoutExpired as exc:
            raise RuntimeError(
                f"Compiler timed out after {COMPILER_TIMEOUT_SECONDS}s"
            ) from exc

        if proc.returncode != 0:
            raise RuntimeError(
                f"Compiler exited with code {proc.returncode}.\n"
                f"STDOUT:\n{proc.stdout}\nSTDERR:\n{proc.stderr}"
            )

        _validate_compiler_output(proc.stdout, proc.stderr)

        compiled_acf = acf_out_dir / "Texture.acf"
        if not compiled_acf.is_file():
            fallback_acf = acf_out_dir / "ConfigData&Texture.acf"
            if fallback_acf.is_file():
                compiled_acf = fallback_acf
            else:
                produced = [p.name for p in acf_out_dir.iterdir()]
                raise FileNotFoundError(
                    f"Texture.acf was not produced by compiler. Output files: {produced}"
                )

        _verify_acf_signature(compiled_acf)
        shutil.copy2(compiled_acf, target_acf)
        size_bytes = target_acf.stat().st_size
        print(f"[5/5] Compiled Texture.acf saved: {target_acf} ({size_bytes:,} bytes)")

    return target_acf, preview_path


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Build clean-room 1-page Texture.acf and preview.png for r15-minitela."
    )
    parser.add_argument(
        "--build-only",
        action="store_true",
        default=True,
        help="Compile Texture.acf and render preview.png (default).",
    )
    parser.add_argument(
        "--output-dir",
        type=Path,
        default=DEFAULT_OUTPUT_DIR,
        help=f"Output directory for Texture.acf and preview.png (default: {DEFAULT_OUTPUT_DIR}).",
    )
    parser.add_argument(
        "--compiler-dir",
        default=None,
        help="Compiler root directory containing Gen/ and file.zip (or set MINITELA_COMPILER_DIR).",
    )
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    args = parse_args(argv)
    build_layout(args.output_dir, args.compiler_dir)
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except Exception as exc:
        print(f"[ERROR] {exc}", file=sys.stderr)
        raise SystemExit(1)

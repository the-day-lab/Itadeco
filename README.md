# Itadeco (Board Sticker Layout Simulator)

English | [日本語](README.ja.md)

**[Download the latest release](https://github.com/the-day-lab/Itadeco/releases/latest)**: unzip and run `Itadeco.exe` (Windows x64).

A Windows app for trying out sticker layouts on a snowboard or skis before you stick them on: place sticker images on a photo of your board and see how it will look. The name comes from the Japanese *ita* (board) and *deco* (decorate).

![Itadeco screenshot](images/screenshot.png)

The user interface is in Japanese.

## Features
- Put the board image at the bottom and stack any number of sticker images on it (drag and drop supported)
- Move, scale and rotate stickers (drag the handles, use the wheel, or type values); flip, duplicate, delete
- Change the stacking order (forward, backward, to front, to back, by number); reorder by dragging in the layer list
- Show/hide and lock stickers
- Crop an image and make a color transparent, e.g. the white background of a sticker photo (Edit → Edit Sticker Image / Edit Board Image). The image files themselves are never changed
- Enter the board's length in cm to see sticker sizes in cm, or size a sticker by cm
- Rotate the board (saved and exported) or just the view (not saved)
- Undo/redo (up to 100 steps)
- Save and open projects (`.itdc`); export the result as PNG at the board's resolution
- Missing images open as an × placeholder, with a message saying which files are missing
- If the app crashes, your work is saved to `name_復旧.itdc` ("recovered")

## How to use
1. Drop a board image onto the window (or File → Open Board)
2. Drop sticker images (or Add Sticker; multiple files at once)
3. Drag stickers into place. The corner squares scale, the circle on top rotates
4. Save the project with File → Save, or export a PNG

To check real sizes, set the board's length (e.g. 154.0 cm) with Edit → Board Length. The selected sticker's width and height are then shown in cm, and Edit → Size in cm sets its size.

## Controls
| Action | Result |
|---|---|
| Click | Select a sticker (the front one wins; click empty space to deselect) |
| Drag a sticker | Move |
| Drag a corner square / the top circle | Scale (keeps aspect ratio) / rotate (Shift: 15° steps) |
| Drag the board or empty space, middle-drag, Space + drag | Pan |
| Wheel | Zoom around the cursor |
| Shift + wheel | Rotate the selected sticker by 15° (with Ctrl: 1°); with nothing selected, rotate the view |
| Right-click | Menu for the sticker under the cursor (or the board when on empty space); also in the layer list |
| Right-drag, R + drag | Rotate the view (not saved) |
| Arrow keys (Shift) | Move by 1 px (10 px) |

| Key | Action | Key | Action |
|---|---|---|---|
| Ctrl+N | New | Ctrl+Z / Ctrl+Y | Undo / redo |
| Ctrl+O | Open | Ctrl+D | Duplicate |
| Ctrl+S | Save | Delete | Delete |
| Ctrl+Shift+S | Save as | Ctrl+Shift+H / V | Flip horizontally / vertically |
| Ctrl+E | Export PNG | Ctrl+H | Show / hide |
| Ctrl+0 | Fit to window | Ctrl+Shift+L | Lock |
| Ctrl+1 | Actual size | Ctrl+] / Ctrl+[ | Forward / backward |
| Ctrl++ / Ctrl+- | Zoom in / out | Ctrl+Shift+] / [ | To front / to back |
| Ctrl+← / Ctrl+→ | Rotate the view by 90° | Ctrl+L | Set layer number |
| Ctrl+R | Reset view rotation | | |

## Supported images
PNG (with transparency; recommended for stickers), JPEG, BMP, GIF (first frame) and WebP. Export is PNG.

## Sample boards
`samples/boards` contains seven common board shapes drawn from scratch (no product images are used), free to use for trying out the app:
round, semi-hammer, hammerhead, square tail, pintail, swallowtail and fishtail. Each is 640×3000 px with a transparent background.

## Sample stickers
`samples/stickers` contains original sticker images, also free to use: icons (`icon_*`) and text-only stickers (`text_*`) in common styles: die-cut lettering, box logos (black and white), outlined lettering and lettering with a white cut edge. All have transparent backgrounds.

## Files
- A project (`.itdc`) is a UTF-8 text file. Images are not embedded; their locations (absolute path and path relative to the `.itdc`) are recorded, so moving the whole folder still works.
- The zoom step per wheel notch and the rotation step can be changed in View → Settings and are saved to `Itadeco.ini` next to the exe.

## Build
Requires Rust (MSVC toolchain, stable).

```powershell
cargo build --release
```

The executable is `obj\rust-target\release\Itadeco.exe` (`.cargo/config.toml` puts build output under `obj\`).

## About development
This app is developed with AI (Claude).

- Editor: Antigravity IDE
- AI: Claude Code for VS Code (extension)
- Language: Rust, with egui for the UI

## License
MIT License

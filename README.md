# HDR JPEG Tuner

[日本語](README.ja.md) | English

A desktop app (macOS / Windows, Tauri + Rust) for HDR photos in the Ultra HDR JPEG format. It **keeps the HDR look as it is** and lets you compare and tune, photo by photo, the **SDR picture** that screens and apps without HDR show, then exports them all at once.

![The main window of HDR JPEG Tuner](docs/images/screenshot-01-main.jpg)

> The app's interface is currently in Japanese. This README gives the Japanese labels with their meaning in parentheses.

## Why

An Ultra HDR JPEG is an ordinary (SDR) JPEG with a gain map that records where and how much to brighten it to get the HDR picture. HDR screens show the HDR; other screens, apps and social networks show the SDR image inside as it is.

The SDR made by the camera often loses the shadows or blows out the sky in high-contrast scenes. The photo looks great in HDR but flat in SDR.

HDR JPEG Tuner rebuilds only that SDR with tone mapping and computes a new gain map, so **the photo still looks the same in HDR**.

## Examples

Left: the camera's SDR. Right: the SDR tuned with this app (both made from the photos in `samples/`).

**Lake and sky** (Laplacian: local contrast): the green of the hills and the texture of the clouds come back.

![Lake and sky: camera SDR and tuned SDR](docs/images/BF_00279_sdr_compare_en.jpg)

**Dark room, bright window** (Laplacian): keeps both the dark room and the clouds outside.

![Room and window: camera SDR and tuned SDR](docs/images/BF_00311_sdr_compare_en.jpg)

**Food close-up** (ACES: filmic, rich): stronger gloss and deeper color.

![Food: camera SDR and tuned SDR](docs/images/BF_00319_sdr_compare_en.jpg)

### Exported Ultra HDR JPEGs

These are the Ultra HDR JPEGs exported with the settings above (scaled down to 1600 px). On an **HDR screen with a browser that supports it** (Chrome, Safari and others) they show the same HDR as the originals; elsewhere they show the tuned SDR.

| Lake and sky | Room and window | Food |
|---|---|---|
| ![Lake and sky (Ultra HDR)](docs/images/BF_00279_uhdr.jpg) | ![Room and window (Ultra HDR)](docs/images/BF_00311_uhdr.jpg) | ![Food (Ultra HDR)](docs/images/BF_00319_uhdr.jpg) |

### HDR strength

The same photo exported as Ultra HDR JPEGs with only the HDR strength changed (the SDR stays the camera's). On an HDR screen, the bright parts of the petals glow more as the strength goes up. On a screen without HDR all three look the same, because the SDR is unchanged.

| 50% (1.3 stops of headroom) | 100% (original, 2.6 stops) | 125% (3.2 stops) |
|---|---|---|
| ![HDR strength 50%](docs/images/BF_00299_hdr50_uhdr.jpg) | ![HDR strength 100%](docs/images/BF_00299_hdr100_uhdr.jpg) | ![HDR strength 125%](docs/images/BF_00299_hdr125_uhdr.jpg) |

Use it to tone down an HDR that is too bright, or to boost one that feels weak. Screens have a brightness limit, so whether you can see the difference at 125% depends on the screen.

## Features

- **Tune the SDR, keep the HDR**: after rebuilding the SDR, the gain map is computed again so the HDR looks exactly as before.
- **Twelve effects to choose from**: Mertens (natural), BT.2390 (subtle), Guided (strong), Hable (filmic), Reinhard (soft), ACES (filmic, rich), AgX (natural roll-off to white), Drago (flat, bright), Laplacian (local contrast), Gain Mask (highlights only), fp Style (tighter shadows, like the original SIGMA fp) and Clear (crisper, keeps the camera's colors), plus the camera's SDR (Original).
- **Choose how strong**: set the effect's strength from 0 to 125% (0% is the camera's SDR). Choosing an effect sets the strongest value that keeps crushed blacks and blown whites in check. Moving the slider turns this off for that photo and effect only (the wand button next to the % switches it).
- **Change the HDR strength too**: adjust the HDR brightness from 0 to 125%. Photos whose HDR strength alone changed are exported without re-compressing the pixels.
- **Compare HDR and SDR while choosing**: overlay with a movable divider, side by side (or one above the other), HDR only or SDR only. Zoom and pan move both sides together, and zooming in shows full resolution.
- **Suggested order**: the effect thumbnails can be ordered by "closest to the HDR", "closest to the HDR's structure", name, or most used. Hovering a thumbnail previews that effect at once.
- **Instant preview**: HDR and SDR are drawn with WebGPU, so moving a slider updates the picture right away.
- **Made for many photos**: open a folder (subfolders included) and the photos are listed in groups of the same settings. Select several photos to tune them together, or drag thumbnails to another group to give them its settings.
- **Originals stay untouched**: exports go to another folder with the same file names. Exif and the JPEG quality settings are taken over from the originals.
- **Pick up where you left off**: your choices are saved automatically and come back the next time you open the folder. Undo and redo are available.

## How to use

### 1. Open a folder

Click "フォルダを開く" (Open folder), press ⌘O, or drag a photo folder onto the window. Unsupported files are left out, with the reason shown.

### 2. Select and compare

Select a photo in the list on the left; its HDR and SDR appear on the right. The list is grouped by settings, with the defaults (HDR 100%, camera SDR) first.

Switch the view with the toolbar that appears when you move the pointer over the photo, or with ⌘1 to ⌘4. Below is the side-by-side view (HDR on top, the tuned SDR below).

![Side-by-side view](docs/images/screenshot-02-side.jpg)

**While you hold the D key** (or the "デフォルト" (Default) button in the toolbar), the original HDR and the camera's SDR are shown, to compare with the untuned photo.

> When the screen cannot show HDR, the HDR side is shown in SDR too (a notice appears above the photo).

### 3. Tune

- **HDR strength** ("HDRの強さ"): choose 0 to 125% with the slider (100% is the original brightness).
- **SDR effect** ("SDRの効果"): pick one of the thumbnails below. Change their order next to the "SDRの効果" heading.
- **Effect strength**: set how strongly the effect applies with the slider.

#### Editing several photos at once

There are three ways to give many photos the same settings. Each one can be undone in one step with ⌘Z.

- **Change settings with several photos selected**: select photos with ⌘-click, Shift-click, ⌘A, or by dragging a rectangle from an empty spot, then change a setting. Only the setting you change applies to all of them; each photo keeps its other settings. For example, you can set the HDR strength of all of them and leave each photo's effect as it is.
- **Copy and paste settings**: select a photo with the settings you want and copy them with ⌘C (or right-click its thumbnail → "設定をコピー"). Then select the other photos and paste with ⌘V (or right-click → "設定をペースト"). The HDR strength, effect and effect strength are all applied together. The copied settings stay while the app is running, so you can paste them in another folder too.
- **Drag thumbnails onto a group**: the list groups photos with the same settings. Drag a thumbnail onto another group, and the photo gets that group's settings. If you drag a selected thumbnail, all the selected photos move together.

### 4. Export

Click "書き出し…" (Export…) or press ⌘E, choose the destination and options, and export.

![Export dialog](docs/images/screenshot-03-export.jpg)

- **Destination** ("書き出し先"): by default `<folder name>_hdr2sdr` next to the photo folder.
- **Export changed photos only** ("変更した画像だけ書き出す"): when off, unchanged photos are copied as they are, so the destination becomes a complete set ready to post.
- **Also export SDR images** ("SDR画像も書き出す"): also writes plain JPEGs without a gain map into an `SDR` folder in the destination.
- **Reproduce the HDR exactly** ("HDRを厳密に再現する"): stores the gain map at full resolution (files become about 1.5 to 2 times larger).

From the second time on, only photos not exported yet or changed since are exported. Existing files with the same name are overwritten only after you confirm, and an export can be cancelled.

### Keyboard

For macOS (on Windows use Ctrl instead of ⌘).

| Action | Keys |
|---|---|
| Move between photos | ← → ↑ ↓ |
| Add to the selection | Shift + arrow, ⌘-click, Shift-click |
| Select all / back to one photo | ⌘A / Esc |
| Switch effects | click the effect row, then ← → |
| Show or hide the thumbnail list / main panel | ⌥⌘1 / ⌥⌘2 (Windows: Ctrl+Alt+1 / 2) |
| Overlay / side by side / HDR only / SDR only | ⌘1 / ⌘2 / ⌘3 / ⌘4 |
| Fit / 100% | 0 (or ⌘0) / 1 |
| Zoom in / out | + / − |
| Show the original HDR and camera SDR | hold D |
| Copy / paste settings | ⌘C / ⌘V (or right-click a thumbnail) |
| Move to the trash group | Delete (or ⌘Delete, or right-click a thumbnail) |
| Undo / redo | ⌘Z / ⇧⌘Z |
| Open folder / export | ⌘O / ⌘E |

Photos you do not want can go to the trash group ("ゴミ箱") at the end of the list. They are left out of the export. The photo files are never deleted or moved, so you can take them back at any time by right-clicking ("ゴミ箱から戻す").

Double-click the preview to switch between fit and 100%. In the overlay view, drag the divider to move it and double-click it to center it.

## Supported files

- **Supported**: JPEGs with a gain map (Ultra HDR, ISO 21496-1). Developed and tested with files from the Sigma BF / fp II.
- **Not supported**: HEIC / AVIF, ordinary JPEGs without a gain map, and images whose base is the HDR (`BaseRenditionIsHDR=True`).

## Download

Get the latest version from [Releases](https://github.com/hisaboh/hdr-jpeg-tuner/releases/latest).

- **macOS** (11 or later, Apple Silicon and Intel): `HDR.JPEG.Tuner_<version>_universal.dmg`. Open it and drag the app to Applications. The app is signed and notarized by Apple.
- **Windows** (x64): `HDR.JPEG.Tuner_<version>_x64-setup.exe`. The installer is not signed, so Windows may show "Windows protected your PC" the first time; choose "More info", then "Run anyway".

Versions after 1.1.0 look for a newer version when they start and show a button when there is one; choose "更新して再起動" (Update and restart) to update inside the app (on macOS also from the app menu, "アップデートを確認…" (Check for updates…)). This connects to GitHub; your photos and settings are not sent. To move on from 1.1.0 or earlier, download the new version from the link above.

To see the HDR, you need a display that can show HDR.

## Building

To build from source instead (how releases are made: [docs/release.md](docs/release.md), in Japanese):

You need [Rust](https://www.rust-lang.org/) (stable), [Node.js](https://nodejs.org/) and the [Tauri prerequisites](https://tauri.app/start/prerequisites/) for your OS.

```sh
cd app
npm install
npm run dev      # run the development build
npm run build    # build the release app (target/release/h2s-app)
```

Pass a folder path at startup to open it right away:

```sh
target/release/h2s-app samples
```

## Command line (h2s)

The same conversion is available from the command line.

```sh
cargo build --release -p h2s-cli

target/release/h2s info samples/BF_00279.JPG                     # gain map information
target/release/h2s rank samples/BF_00279.JPG                     # effects ordered by closeness to the HDR
target/release/h2s convert samples/BF_00279.JPG -o out.jpg --method llf --sdr 100   # full-resolution export
target/release/h2s render samples/BF_00279.JPG -o small.jpg --size 1600 --method llf --uhdr   # scaled-down copy
```

Effect names: `mertens` `bt2390` `guided` `hable` `reinhard` `aces` `agx` `drago` `llf` (Laplacian) `gainmask` `fp_shadow` (fp Style) `clear`. `--hdr` sets the HDR strength (%) and `--sdr` the effect strength (%).

## Sample photos

[`samples/`](samples/README.md) has six Ultra HDR JPEGs to try (a bright sky, a dark subject, sea spray, a room with a window, a portrait-orientation photo and food).

## Layout and design records

| Path | Contents |
|---|---|
| `app/` | The desktop app (Tauri; the page in `app/ui/`, the Rust side in `app/src-tauri/`) |
| `crates/h2s-core/` | Ultra HDR reading and writing, tone mapping, metrics (Rust) |
| `crates/h2s-cli/` | The command line tool `h2s` |
| `proto/` | Prototypes used to compare methods (Python) |
| `docs/adr/` | Architecture decision records ([index](docs/adr/README.md), in Japanese) |
| `docs/hdr-to-sdr-methods.md` | A study of ways to make SDR from HDR (in Japanese) |

## License

The source code is under the [MIT License](LICENSE).

# RUST DESKTOP UI SPEC
<!-- Audience: AI coding agents. Format: rule IDs, MUST / NEVER / PREFER, numbers in px (logical). Framework-neutral; egui 0.38 notes marked `egui:`. Design terms (accent, token, trace, eyebrow…) MUST NOT appear in product UI text. -->

scope: any Rust desktop tool (egui/eframe primary; iced, Slint, Tauri map 1:1). Domain-agnostic.
glossary: accent=sole brand colour · ink=`label` · paper=`window` · board=`content` · rail=always-dark command bar + sidebar.

## P · PRINCIPLES (override everything below)
P1 accent: ONE colour; means only "here" (current page/segment) or "press" (primary action). fill only, ink text on it. NEVER large areas, NEVER as text/line in light theme.
P2 shape: radius 0 everywhere. cut corner (bottom-right) = pressable; containers/images/text never cut.
P3 red = delete only. warn/fail/attention = amber; success = green; always with text.
P4 group by spacing, not lines. group gap > item gap > in-group gap. lines only: table rows, fixed-region edges, chart axes.
P5 no jumping: state change (hover/select/load/number change) MUST NOT change any outer rect. clicking a control MUST NOT move it or its row. conditional controls → disabled, NEVER hidden. digits monospace.
P6 never block UI: work > ~50 ms → background thread; long work → progress + cancel.
P7 motion 100–250 ms, linear/ease-out, no bounce/scale-pop; off when reduce-motion.
P8 grid + left (Swiss): every control on a shared set of column lines; text left-aligned; hierarchy by weight/size/whitespace, never decoration.

## C · COLOUR
C1 components read colour ONLY via tokens; no hex literals outside theme module. light & dark are two full themes, not inversions.
```
token        light     dark      use
window       #F4F4F2   #191919   window bg (never pure white/black)
content      #FFFFFF   #222222   boards, inputs, menus, dialogs
fill         #E4E4E0   #2E2E2E   buttons, rails, chips
fill_strong  #D9D9D6   #3A3A3A   pressed
label        #161616   #EDEDED   body, titles
secondary    #5C5C5C   #A3A3A3   secondary text, field labels
tertiary     #9A9A96   #6A6A6A   disabled, placeholder (never required info)
separator    #D9D9D6   #353535   1px lines
accent       #FFFA00   derived(C4)
on_accent    #161616   #161616
accent_soft  mix(accent,content,.26)            selected chip, rail current bg
trace        =label    =accent  "marks here" lines: focus ring, cursor, selected border
red          #B3261E   #FF8A7A  delete only
orange green teal blue purple gray
  light #B26A00 #1E8E3E #0E7F8D #1F5FBF #7A4FC4 #6E6E6E
  dark  #F0B43C #3DDC84 #40C8E0 #7AA7FF #BF9BFF #A3A3A3
rail (both themes): bg #161616, hover #232323, text #B8B8B8, bright #EDEDED
```
C2 accent area per screen: current nav item, selected segment, ONE primary button, toast flag. nothing else.
C3 any line that marks "here" uses `trace`, never `accent`. components never branch on theme.
C4 user-chosen accent: store one value. light = keep hue/chroma, raise lightness until ink on it ≥ 7:1. dark = chroma ×0.82, lightness toward mid until ink ≥ 7:1 AND as line on dark paper ≥ 4.5:1.
C5 status = tint: 1.5px status border + status 16% into content bg + ink text. NEVER saturated solid bg with text, NEVER single side stripe.
C6 user category colours: tint or small square beside the name; name always written.
C7 NEVER soft shadow, glow, gradient (except C-slider tracks S3), blur.
C8 charts: NEVER accent. single series = neutral ink `mix(content,label,.5)` and its shades (heatmap `mix(content,label,.12+.6k)`). categories = [blue,teal,green,orange,purple,gray,red] at similar chroma.
C9 theme: default follow system; segmented 跟隨系統/淺色/深色, persisted; switch = swap tokens only, no rebuild/restart.

## T · TYPE
T1 fonts from OS font dir, NEVER bundled (CJK = 10–20 MB). fallback chain → framework font.
```
role   windows                         macos            linux
ui     Segoe UI + Microsoft JhengHei   SF Pro + PingFang Noto Sans + Noto Sans CJK
bold   Segoe UI Semibold + JhengHei Bold  same family bold
mono   Consolas                        SF Mono          Noto Sans Mono
symbol Segoe UI Symbol/Emoji           system           Noto Emoji
```
T2 bold = separate family (egui: `FontFamily::Name("bold")`), never faux bold.
```
name          size  weight            spacing
page title    26    bold              +14 below
dialog title  18    bold
section       16    bold, label ink   +20 above, +4 below (hugs its content)
body/button   14    regular
help          13    regular
status/note   12    regular           MIN size for any text
eyebrow       10–11 bold caps tracked English only, e.g. `// SETTINGS`
```
T3 title MUST differ from body by ≥ 2 size steps + bold; never distinguished by colour/bg.
T4 page header = eyebrow (EN) above title (native lang). CJK-only product may drop eyebrow.
T5 numbers monospace; numeric table columns right-aligned. follow OS DPI/text scale; never clip text.

## D · DIMENSIONS
```
ROW (control height)  32 default | 28 dense toolbar | 36 roomy; same row = same height
button padding        (14,4)  egui: spacing.button_padding; + half cut on right. need width → widen button, not padding
input padding         (12,7)  text ≥ 6 from border
item spacing          (10,10) egui: spacing.item_spacing
cut                   small 7, button 8
icon                  in-button 16, nav 18–20, empty state 40–44
icon button           ROW × ROW square
gaps                  sp1 6 (title→control) | sp2 10–12 (items, rows) | sp3 20–28 (groups, header→content)
page margin           L/R 24, top 14, bottom 24 (bottom ≥ top: content never touches status bar)
command bar           height ROW+16, vertical padding 8 (buttons NEVER touch bar edges)
status bar            height ROW
scrollbar             6 wide, square handle, min 36
menu/dropdown         row 24, padding (12,2), frame margin 4 (denser than controls)
inner text inset      text inside card/button/swatch ≥ 10 from edge
dialog                padding L/R 24, top 20, bottom 18; width 420–640
```
D1 button row: first flush left, last flush right, primary rightmost.

## A · ALIGNMENT (table, not chat bubbles)
A1 one label column per page (e.g. 96); all controls start on one line; field widths fixed (e.g. 240) or one shared ratio.
A2 list rows have identical cells. unavailable action → disabled control in that cell, NEVER text or blank.
A3 small extras (swatch, hotkey, index) live inside the label column so the name column aligns with forms above.
A4 column width = widest member. every button/combo in a column gets that width (e.g. 3×ROW+2×gap), sized so the longest text ("移到垃圾桶") fits.
A5 groups of like small buttons (tokens, tags, field toggles, colour swatches) = equal-width grid: fixed column count, equal cells, short last row keeps cell width. NEVER wrap-by-text-length flow.
A6 side panel = table: name column fixed (e.g. 84) + control area. n controls → n equal cells filling to panel right edge. switches, colour pickers, segmented also end at right edge.
A7 swatch rows in one panel share one cell count (e.g. 5) so their columns line up across rows (picker + 4 presets; 3 text colours use cells 1–3).
A8 egui: compute cell width ONCE per row before adding items (`available_width` shrinks as items are added).
A9 text left-aligned: titles, labels, help, list content, empty state, dialog body. exceptions: text inside buttons/segments, single-line hint over image ("讀取中…"), chart ticks. labels left of controls: left-aligned, vertically centred.
A10 Swiss: few fixed columns (rail | content | side panel); content splits 2–4 integer-ratio columns. section gap 18–24 ≫ row gap 10. no decoration; photos are the only large images.

## L · LAYOUT & NAV
```
┌ 3px tri-colour strip (optional) ──────────────────┐
│ command bar (rail, ROW+16): app name, global acts │
├──────────┬────────────────────────────────────────┤
│ sidebar  │ header: eyebrow/title/help   [toolbar] │
│ (rail,   ├────────────────────────────────────────┤
│ collapse)│ content (only the overflowing block    │
│          │ scrolls)                               │
├──────────┴────────────────────────────────────────┤
│ status bar (ROW): data, progress, counts          │
└───────────────────────────────────────────────────┘
```
L1 one nav type: ≤5 pages → tabs in command bar; ≥6 or grouped → collapsible sidebar (open 168–220, collapsed 48–52 centred icons, collapse button never moves).
L2 sidebar group labels: small text, no divider lines, left edge aligned with item icons (not with rail edge). first label starts at the content top (level with the page eyebrow); no extra top padding.
L3 current nav item: accent thin border + accent_soft bg + cut, OR full accent + ink.
L4 shortcuts: Ctrl+1…9 follow rail order (removing a page renumbers automatically; key list length = page count); Ctrl+\ toggles sidebar.
L5 min window size (e.g. 980×640).
L6 header right = toolbar, NEVER wraps (narrow → icon-only + tooltip). positions fixed: view switch (card/list) rightmost; state-dependent controls always shown, disabled when N/A; variable-width text (counts) nearest the title so it pushes nothing. egui `right_to_left`: first added = rightmost → add fixed controls first, text last.
L7 header actions (open file, pick from library, export…) = icon + text, same style as command bar buttons.
L8 scroll the smallest overflowing block; header/toolbar/table head/action row/status fixed. no nested same-direction scroll. thousands of rows → virtual scroll. keep scroll position across page switch/refresh.
L9 panels, table columns, label columns fixed or ratio width; never content-sized. loading placeholders same size as result.
L10 secondary content stacked below a scroll area (summary lines, plan, legend) reserves its MAXIMUM height (max lines × line height) always, so the scroll area above never resizes as lines appear. cap lines (e.g. 6) with "…還有 n 個" as the last; never clip.
L11 a scroll area fills its column to the container's right edge (auto_shrink off in x): the scrollbar sits on the dialog/panel edge, never mid-content.
L12 first-seen size is final: no action may change any component's size or position except a deliberate user resize/expand (collapsible sections, 照片資訊). conditional lines (notes, errors, status) reserve their row always (empty = " "); long text in a fixed column wraps or truncates (+ tooltip), never widens it. dialogs: grids get min/max column widths, titles truncate. a button label in a fixed-width panel must fit it (short label, details in the tooltip): one over-wide child widens every row after it.

## W · WIDGETS
W1 value type → widget:
```
on/off                 switch (square; on = accent track + ink knob). NEVER checkbox
2–5 exclusive          segmented (current = ink bg, inverted text)
≥6 exclusive           dropdown
multi-select/filter    toggle chips (on = accent_soft bg + accent border + ink; no tick)
bounded number         slider + editable value box (~4:1); double-click resets (W4)
unbounded/precise      drag-value field
short text             single-line input (placeholder = format hint, never the label)
long text              multiline; monospace for code/rules
colour                 swatch button + picker popup
file/folder            "選擇…" button + drop zone + current path
```
W2 buttons:
```
primary  accent bg + ink + cut       ONE per region (submit/apply/save)
normal   fill bg + ink + cut
danger   red text or red border      delete/clear; always confirm
icon     square + line icon          toolbar; tooltip REQUIRED
```
hover: border→secondary; pressed: fill_strong; border width identical in all states. disabled: tertiary text + tooltip saying why. slow action: button text → progress ("處理中 3 / 120"), not a spinner only.
W3 slider track encodes meaning (no accent) for colour/light params, left→right:
```
temperature             blue → yellow
tint                    green → magenta
exposure/highlights/shadows/whites/blacks/brightness   black → white
saturation/vibrance     gray → increasingly vivid
hue shift of band X     neighbour hue → X → other neighbour
sat / lum of band X     gray → X  /  dark X → light X
hue 0–360               full hue wheel
grading saturation      gray → selected hue
```
other params (contrast, texture, feather, radius, angle) = accent fill. handle + value box unchanged. egui: add `Slider`, then paint `Mesh` gradient over rail (x = slider rect left … +`slider_width`, h = `slider_rail_height`) and repaint handle on top.
W4 slider reset: double-click on the name cell OR on the slider itself → default value. egui: `Slider` senses drag only, so `response.double_clicked()` is never true; use `r.hovered() && ui.input(|i| i.pointer.button_double_clicked(Primary))`. tooltip "按兩下回到預設值".
W5 boards: content bg + 1px border, title outside top-left (eyebrow + bold), sp3 between, no extra lines.
W6 list rows: fixed height; hover = whole-row soft bg; selected = accent_soft bg OR trace left bar (pick one app-wide). tables: fixed head, id column left, actions right, only head underline + row lines.
W7 thumbnails: square corners, dark bg #111113, fit (never crop), selected = 1.5px neutral line mix(content,label,.55): quieter than any category tag; hover fainter still (mix .3). category on a thumbnail = tag (its colour + its name, text black/white by luminance, 20h, top-left inset), never a bare colour bar. card text on card's own bg, inset ≥ 10. hover-only tools: test pointer-in-card rect (`ui.rect_contains_pointer`), NEVER the card's `hovered()` (flickers when over the tool).
W8 dialogs: confirm (title, one sentence, cancel + verb action) | form (fixed title, only fields scroll, fixed action row). actions bottom-right, primary rightmost; Enter = primary, Esc = cancel. click-outside closes confirm, NEVER form. delete confirm states what, how many, reversible?; button = verb ("刪除 12 張"), never "確定". many fields → a page, not a modal.
W9 feedback:
```
done         toast: dark, status-colour flag, 3–4 s, non-blocking
long job     status/inline progress + "step n / total" + cancel
partial fail dialog listing failures + reasons, copyable
error        what happened + what to do; no codes/stack (behind "複製詳細資訊")
empty        icon + one full sentence + one action ("開啟資料夾")
```
W11 text/icon axis: egui places button content by the PARENT layout's align2 — a ROW-tall button in a top-aligned row (horizontal_top, top_down, wrap with Align::Min) shows its text high. fix once: button_padding.y so text+padding ≈ ROW; rows of buttons use Align::Center. CJK fallback font (JhengHei) gets FontTweak y_offset_factor ≈ -0.09 so its ink centres with Latin and icons. verify by measuring ink extents in a screenshot, not by eye.
W10 icons: vector only (SVG path → draw commands), stroke 1.5, square caps, sharp joins. NEVER text glyphs as icons (✓ ✗ ▲ ▼ → ★ ⌫). theme toggle shows CURRENT theme (sun/moon/auto).

## S · IMAGE STAGE (every single-photo view: viewer, organize, all edit tools)
```
┌──────────────────────────────────────┐
│ name tag                 category tag│
│              photo (fit)             │
│ ▸ 照片資訊                ▶ ↺ 31%    │
└──────────────────────────────────────┘
```
S1 bottom-left "照片資訊" toggle (closed 112×28). open grows upward, width 300: histogram 72h (RGB translucent + luma layer; amber corner marks when >0.5% clipped) · 死黑/死白 % · file · size/dimensions · shot time, camera, lens, focal, aperture, shutter, ISO, EV, style. open state global (ctx data), kept across photos and pages.
S2 bottom-right zoom bar (rail class, translucent dark, width hugs content): zoom %, reset, page extras (hold-to-compare original, link toggle).
S3 zoom: wheel/pinch around cursor point, 1×–16×; drag pans when >1×; double-click → fit; image edges never leave the frame. existing key shortcuts unaffected.
S4 compare (sync view): drag a thumbnail onto stage → drop highlight + "放開以並排比較" → split into 2 panes (8 gap); link toggle (default on) zooms/pans both. also via context menu "並排比較"; close button bottom-right of pane 2; clicking either photo of the pair ends compare.
S5 overlays never push or resize the photo area.
S6 histogram computed off the per-frame path, cached per photo, sample cap ~250k px.
## G · PROGRESS (EndField)
G1 progress = 24 equal cells, gap 2, height 8; lit cells accent, unlit `fill`; reading zero-padded monospace "063%". NO spinners, NO smooth bars.
G2 unknown total: a 4-cell lit run walks left→right (only allowed loop; repaint ~80 ms only while shown).
G3 block form = exactly ROW: label (12, secondary) left + reading right on line 1, cells on the bottom edge. inline form (status bar) = cells 140×8 + "label n/total 063%".
G4 a progress block takes the SAME slot as what it replaces (button or status line): never inserted as an extra row.

## E · MULTI-TOOL EDITING (several tools on one picture)
E1 one shared picture (full + preview copy + version). every tool reads it; a tool's result replaces it in memory.
E2 results replace the shared picture ONLY on an explicit action: 暫存 (memory) or 儲存 (file). switching tools never applies anything by itself (user decides what is committed).
E3 the tool that made the current picture keeps its settings (no reload); others reload from it.
E4 full-size work (decode, preview shrink, apply, encode) runs on worker threads; the UI thread only swaps the finished image + preview in. NEVER clone or resize a full-size image on the UI thread.
E5 a result whose source version is no longer current is dropped (another picture opened meanwhile).
E10 every preview stage zooms (wheel at pointer) and pans (drag on empty stage, middle-drag anywhere); tool handles added after the pan surface win. dark bar bottom-right: tool toggles (hide frames/handles, preview result), fit, zoom %.
E9 entering a tool straight from a page that has a current photo (organize) loads that photo, unless the tool already has it (keeps its edits).
E6 auto button sets every section it names (e.g. white balance, tone, presence, colour mixer) in one step; one reset-all beside it; both above the tool's tabs.
E7 masks: weight map 0..1 at ≤512 px, sampled bilinear at any output size; blend = original + (edited − original)·w. modes off / protect subject / protect background; range + feather sliders; optional translucent red overlay on the protected part.
E8 radii/sizes in settings are defined at preview size and scaled by long-edge ratio, so draft, preview and export match.

## M · OPTIONAL AI MODELS
M1 models are never bundled: downloaded on demand into cache `models/` (FS3); exe size budget unaffected.
M2 runtime loaded dynamically (e.g. `ort` with `load-dynamic`; DLL downloaded with the first model). no link-time dependency.
M3 every model feature has a no-model fallback; selector = dropdown [fast estimate | AI name]. below it ONE fixed ROW slot, always present: download button (AI chosen, model missing) | progress (downloading) | status line (otherwise). appearing/finishing a download moves nothing.
M4 download button text = model name + MB (after a failure: "下載失敗，重試（n MB）", error in tooltip); tooltip = purpose + source host + where stored.
M8 one download state per model shared by every screen (tool slot, settings): starting in one shows progress in all; a finished download re-runs the tool that wanted it.
M5 download to `*.part` then rename; system tools (curl/tar) over HTTP/zip crates; own thread, not the compute pool.
M6 run failure → silent fallback + one-line note "改用快速估計：<reason>".
M7 settings has an "AI 模型" section: per model status cell (fixed width: size / 未下載 · MB / error / progress) + 下載 + 刪除 (confirm); runtime status; folder path.

## I · INTERACTION
I1 states for every control: default, hover, pressed, keyboard focus, disabled, loading; data areas also empty, error. NEVER change outer size.
I2 keyboard: everything reachable; tab order = reading order. focus ring (trace 1.5px) keyboard-only. standard: Ctrl+O open, Ctrl+S save, Ctrl+Shift+S save as, F5 refresh, Delete, Ctrl+C, Esc cancel/close, Space preview/peek. single-key shortcuts disabled while a text field has focus. shortcuts in tooltips ("存檔 (Ctrl+S)"), not on screen.
I3 popups: trigger again = close; Esc closes; click-outside closes. tooltip delay ~400 ms. context menu only duplicates actions available elsewhere.
I4 drop target: whole content area accent_soft overlay + "放開以開啟".
I5 destructive/bulk file ops: show plan/preview first (what, where), then confirm. offer undo if possible, else say so in confirm. settings apply instantly + autosave (no "save settings" button).

## X · COPY
X1 no instructions on screen; put in tooltip or empty state. buttons = verbs ("套用整理"), titles = nouns.
X2 one sentence: "已匯出 24 張到 D:\Out", never "操作成功！".
X3 thousands separators, space before unit ("1,024 張", "12.4 MB"), 24h time.
X4 errors never blame the user, never expose internals (`io::Error`, panic). one name per concept app-wide.

## R · RUST STRUCTURE
```
src/
  main.rs       window options, fonts, start app
  paths.rs      config (Roaming/XDG config) vs cache (Local/XDG cache) dirs
  store.rs      settings JSON, atomic write
  <domain>.rs   business logic; imports NO UI types; unit-tested
  ui/
    mod.rs      App state, Page enum, NAV table, dialogs, shortcuts, status bar
    theme.rs    tokens, styles, custom widgets (ONLY file with hex colours)
    icons.rs    vector icons
    viewer.rs   shared image stage (S*)
    <page>.rs   per page: struct State + fn page(app: &mut App, ui: &mut Ui)
```
R1 domain returns data + `Result<_, String>`; UI decides presentation.
R2 page state (filters, scroll, typing) in its `State`; shared (data, settings, toasts) in `App`.
R3 dialogs are data: `enum Dialog { Confirm { title, body, button, action }, … }` in `App`, drawn once per frame; confirm → `fn confirmed(&mut self, action)`.
R4 theme API:
```
Tokens, tokens(dark, accent), t(ui)        tokens; t() reads ctx data (theme switch needs no rebuild)
apply(ctx, accent)                          Style per theme via ctx.style_mut_of + style provider
ROW, CUT, RAIL/ICON/PRIMARY/DANGER classes
primary(text), danger(text)                 class-tagged buttons
icon(ui,glyph,tip,enabled), icon_toggle, icon_cell(ui,width,…), icon_button(ui,enabled,button,glyph,primary), with_icon_room(text)
segmented, switch_row, form_row, name_cell(ui,width,label,sense), section, page_header, grid(ui,count,cols,gap,make), cell_width(ui,n)
empty_state, toast, tinted, mix(a,b,t), from_hsl
```
R5 egui style: `CornerRadius::ZERO`, `Shadow::NONE`, expansion 0; cut corner = background triangle over bottom-right or convex pentagon; `bg_stroke` width equal across inactive/hovered/active/open. class-based button styles need eframe feature `experimental` (StyleProvider); else wrap `Button::fill()/stroke()`. disable `default_fonts`.
R6 removing a feature: delete its page, module, Page variant, NAV row, State field, Dialog/Confirmed variants, icons, bundled assets, README lines, tests; then build and delete every newly dead item the compiler reports (`dead_code`, unused imports).

## F · PER-FRAME COST
F1 NEVER in `ui()`: I/O, decode, sorting large lists. cache keyed by version+params; recompute on input change only.
F2 virtual scroll (`ScrollArea::show_rows` or own visible range).
F3 texture budgets: thumbs LRU 500–1000; large images memory budget (e.g. 640 MB); pin what's on screen.
F4 no repaint requests when idle; background completion → `ctx.request_repaint()`.

## B · BACKGROUND WORK
```
pool + queues    many small jobs (thumbs, headers, hashes); fixed threads; priority queues (current image > visible thumbs > background scan); visible = LIFO
latest-wins      slider previews; keep only newest request; drop stale results by version
one-shot task    batch move/rename/export; one thread + progress (Arc<Atomic*> or channel); cancellable; result → UI logs + toasts
```
B1 results via mpsc/crossbeam channel, drained with `try_recv` at frame start.
B2 after sending a result the worker MUST call `ctx.request_repaint()` (clone of Context). without it results appear only on next mouse move.
B3 every request carries a generation; bump on folder/image change; drop older generations.
B4 pixel ops: rayon by row; UI thread never waits.
B5 show placeholder/progress immediately after dispatch.
B7 colour pickers: own popup at a fixed width (picker square + sliders + HEX field); swatch shows its hex when ≥70 wide. NEVER egui's stock picker (its number fields resize the popup).
B6 native file dialogs (open/save/folder) run on their own thread; result returns as a message handled next frame; one dialog at a time. a save dialog belonging to an export runs on the export thread before the work; cancel = silent.

## FS · FILES
FS1 atomic writes (`*.tmp` → rename).
FS2 high-frequency data (marks per keypress): debounce ≤ 1 write / 300 ms; flush in `on_exit`.
FS3 cache (deletable, Local) separate from config (Roaming).
FS4 bulk file ops: pure-data plan (previewable) → execute; name clash → numeric suffix, never overwrite; per-item success/failure log.

## Z · SIZE & STARTUP
```toml
[profile.release]
opt-level = 3        # image/numeric heavy; pure UI may use "s"
lto = true
codegen-units = 1
strip = true
panic = "abort"
[profile.dev.package."*"]
opt-level = 2
```
Z1 enable only needed features (image formats; eframe without default fonts/unused backends).
Z2 prefer OS facilities over bundling (system fonts, `rfd` dialogs, Windows WIC for HEIC).
Z3 no dependency for a few lines.
Z4 release on Windows: `#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]`.
Z5 startup: only first-frame work; previous folder/list loads in background.

## Y · ACCESSIBILITY & OS
Y1 contrast text ≥ 4.5:1, non-text ≥ 3:1, both themes. never colour-only meaning.
Y2 custom widgets expose `response.widget_info(|| WidgetInfo::…)`.
Y3 follow DPI/scale; min hit target 24×24.
Y4 persist window size/pos, sidebar state, last folder. CLI args + drag-drop open; reveal in explorer = `explorer /select,<path>`.

## Q · PRE-SHIP CHECKLIST
look
- [ ] light/dark/system checked; switch without restart or flash
- [ ] accent only: current nav, one primary, selected segment, toast flag; never in charts or thumbnail selection
- [ ] colour-coded tags carry their name
- [ ] native file dialogs never block the window
- [ ] red only for delete; no radius/shadow/gradient (except S-tracks); cut = pressable only
- [ ] same-row equal height; button rows flush both ends; groups by spacing
- [ ] one label column per page; list cells identical (disabled not hidden); straight column lines visible
- [ ] column members equal width (longest text fits); small-button groups & swatch rows are equal-cell grids
- [ ] side panel rows: name column + equal cells, all right edges aligned
- [ ] text left-aligned (except button/segment/hint-on-image)
- [ ] colour/light sliders have meaning tracks; every slider resets on double-click (name or rail)
- [ ] section 16 bold, page title 26 bold; text ≥ 12; digits monospace
- [ ] text inset ≥ 10 in cards/buttons; sidebar group labels aligned to icons
- [ ] command bar buttons have ≥ 8 above and below; page bottom margin ≥ top
- [ ] header actions have icons; no text glyphs as icons
- [ ] every photo stage: info+histogram bottom-left, zoom bar bottom-right; zoom/pan/double-click fit
- [ ] content under a grid/list reserves its max height (grid never resizes; no clipped lines)
- [ ] scrollbars on the container's right edge
- [ ] edits commit only on 暫存/儲存; AI features work without the model; download never pushes rows
- [ ] open every dialog/collapsible with the longest real data: width unchanged
- [ ] charts: dots/bars keep a full radius clear of axis text (own column/strip for labels)
performance
- [ ] nothing heavy per frame: derived data (plans, counts, stats) cached by data version
- [ ] caches bounded (thumb textures, decoded images by bytes); full-size images never copied on the UI thread
interaction
- [ ] no size change on hover/press/select/disable/load; clicked controls and their rows never move
- [ ] hover-only tools don't flicker (pointer-in-rect)
- [ ] every icon button has a tooltip; disabled ones say why
- [ ] keyboard-only main flow; focus ring keyboard-only; single-key shortcuts off in text fields
- [ ] Esc closes every popup/dialog; destructive & bulk ops previewed or confirmed
- [ ] empty / error / loading states designed
performance
- [ ] 10k items scroll smoothly (virtual scroll, texture caps)
- [ ] no I/O/decode/sort on UI thread; slider drag keeps frame rate
- [ ] stale results never overwrite new ones (generation)
- [ ] every background completion repaints (result shows without moving the mouse)
- [ ] idle CPU ≈ 0; pending writes flushed on close
ship
- [ ] `cargo clippy` clean, `cargo test` passes, domain logic tested
- [ ] release has LTO + strip; exe size recorded
- [ ] config/cache paths in README; clearing cache never touches user data
- [ ] removed features leave no dead code, assets, or README lines (R6)
- [ ] no design jargon or internal error types in UI text

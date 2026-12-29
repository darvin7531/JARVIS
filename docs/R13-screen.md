# Point to something in the active Hyprland window

Launch one exchange from an explicit owner action, such as a hotkey. Keep the target window focused and the pointer still. Close private notifications first: **the image is the visible rectangle of the active window**, including anything over it or visible through it. It is not an isolated application buffer. The client must be trusted with all those pixels.

The command needs an unlocked Hyprland session with the `locked`, `activewindow`, `monitors` and `cursorpos` JSON queries, screencopy permission for `/usr/bin/grim`, layer shell, and a private `XDG_RUNTIME_DIR`. On Arch the additional packages are `grim`, `gtk3`, `gtk-layer-shell`, `python`, `python-gobject` and `python-cairo`. The renderer is embedded at build time and uses `/usr/bin/python3` only for this exchange. Keep `WAYLAND_DISPLAY` and `HYPRLAND_INSTANCE_SIGNATURE` from the same session. There is no X11 fallback.

## Local client contract

- `jarvis screen once --allow-capture` grants one capture. It ignores stdin and exits after delivering the image.
- `jarvis screen once --allow-capture --allow-highlight` additionally grants **one local comparison capture** and one temporary marker. This invocation needs both stdin and stdout as separate anonymous pipes. Without the second flag, only stdout needs a pipe. Regular files, terminals and named FIFOs are refused for image output.
- Read one UTF-8 JSON line, then exactly `png_bytes` raw PNG bytes. Do not wait for EOF before writing a marker. The header includes `frame_id` (random per invocation), numeric `monitor_id`, `width`, `height`, `origin` (global logical `[x,y]`), `scale`, `transform` and `cursor` (image-local `[x,y]`, or `null` outside the crop). `grim -c` requests the cursor in the image itself.
- For a marker, send one UTF-8 JSON object, at most 1024 bytes, then close stdin. Copy both IDs from this frame. `x`, `y`, `width`, `height` are integers in **image pixels** from the top left. The rectangle must be nonempty and wholly inside the image. `label` is optional plain text, at most 48 characters, no controls. Unknown fields, trailing objects, and missing IDs fail. There is no click, pointer move or command field.

This owner-side example marks the centre of a static window. Run it from a hotkey or with a non-sensitive test window active. It discards the PNG without saving it:

```python
import json, subprocess

args = ['jarvis', 'screen', 'once', '--allow-capture', '--allow-highlight']
with subprocess.Popen(args, stdin=subprocess.PIPE, stdout=subprocess.PIPE) as p:
    header = p.stdout.readline()
    if not header:
        raise SystemExit(p.wait())
    frame = json.loads(header)
    n = frame['png_bytes']
    if len(p.stdout.read(n)) != n:
        raise SystemExit('Incomplete image')
    w, h = min(frame['width'], 80), min(frame['height'], 48)
    mark = dict(frame_id=frame['frame_id'], monitor_id=frame['monitor_id'],
                x=(frame['width']-w)//2, y=(frame['height']-h)//2,
                width=w, height=h, label='Centre')
    p.stdin.write(json.dumps(mark).encode())
    p.stdin.close()
    raise SystemExit(p.wait())
```

Exit zero means the requested exchange completed. On failure, read the final `error` on stderr. `screen_denied` means no valid grant or the session is locked; `screen_pipe_required` means the transport is wrong. `screen_unavailable`, `screen_capture` and `screen_overlay` indicate session, screencopy or renderer problems. `screen_busy` means another exchange holds the session lock. `screen_invalid` means unusable geometry, metadata or marker. For `screen_stale`, discard the answer and request a new frame explicitly. Closing the pipe without a marker cancels display. Do not retry capture in the background.

## What the owner sees

Before **each** capture, a red-edged `JARVIS / SCREEN CAPTURE` notice appears on the target output. The renderer clears the surface, unmaps it and synchronizes with Wayland before acknowledging. If the notice fails, capture is refused. Stderr emits `{"screen":"capturing"}` and `{"screen":"hidden"}` around the capture itself. The marker is a short-lived cyan outline. Both layers use namespace `jarvis-screen`, keyboard mode `NONE`, no exclusive area and an empty input region. Exclude that namespace from compositor blur, dimming and animations if custom rules interfere.

The CLI reads the [Hyprland socket](https://wiki.hypr.land/ipc) directly. It validates the active window, cursor and output layout before and after each grab. It swaps mode axes on odd transforms and rounds the rotated size divided by the output scale. GDK must agree on exactly one logical output rectangle. `[window origin − monitor origin + marker offset]` gives the local overlay position: `grim -s 1` makes one PNG pixel one logical unit, including on fractional scales. Negative origins are valid. A window crossing outputs, extending offscreen, overlapping ambiguous outputs or exceeding 16,777,216 logical pixels is rejected, never widened to a whole display.

Moving the window to another workspace invalidates the frame, even when its pixels and position stay the same. [Hyprland 0.57.2](https://github.com/hyprwm/Hyprland/blob/v0.57.2/src/ipc/s1/Commands.cpp#L465-L502) identifies named and special workspaces by `type` and `address`, without a numeric `id`. The display name can change independently. Older replies with a numeric `id` remain supported.

The frame expires 12 seconds from the first grab. The comparison must finish with more than two seconds left. The second PNG stays local and must match exactly; animation, a blinking caret, scrolling or cursor movement can invalidate the answer. During display the CLI rechecks geometry, focus and pointer about every 100 ms. There is no continuous pixel monitoring. A change between observations or after the last grab can still make a suggestion inaccurate.

The flags belong to the trusted launcher, never to the model. They do not authenticate a human or isolate programs running as the same UID. The CLI has no network, clipboard, journal or screenshot-file destination. The receiving client controls further handling; do not attach stdout to logs, a remote provider or an untrusted pipeline. OS swap, crash reporting and unrelated screen recorders remain outside this contract.

## Verification

The GUI-free CLI tests are `cargo test --locked --test r13_screen`; geometry and freshness are in `cargo test --locked --bin jarvis screen::`. After `cargo build --locked`, `bash tests/fixtures/r13_screen.sh` is for disposable GitHub-hosted Ubuntu only. It uses a private headless Sway compositor, an actual focused GTK window, `grim` and the production layer. Only Hyprland's metadata socket is a fixture. It checks notice and highlight pixels, clean capture, focus, concurrent exclusion, session lock, changed content, replay and unexpected fields.

For hardware acceptance, the owner should repeat the example on each real Hyprland output, including a rotated or fractional one, and verify exact placement, readable labels, unchanged pointer, keyboard focus and click-through. Switch windows or scroll during the exchange and confirm that the old marker is refused. Confirm compositor screencopy denial exposes no image. A headless Sway run cannot establish those Hyprland or hardware results.

#!/usr/bin/env bash
# Disposable GitHub-hosted Ubuntu runner only. Never connect to the host session.
set -euo pipefail
[[ ${GITHUB_ACTIONS:-} == true && ${RUNNER_ENVIRONMENT:-} == github-hosted ]]
sudo apt-get update -qq
sudo apt-get install -y --no-install-recommends sway grim wtype python3-gi python3-gi-cairo \
    gir1.2-gtk-3.0 gir1.2-gtklayershell-0.1 fonts-dejavu-core \
    pipewire-bin pipewire wireplumber mako-notifier libnotify-bin dbus-daemon
umask 077
export XDG_RUNTIME_DIR
XDG_RUNTIME_DIR=$(mktemp -d "${RUNNER_TEMP:?}/r13.XXXXXXXX")
unset DISPLAY WAYLAND_DISPLAY WAYLAND_SOCKET SWAYSOCK DBUS_SESSION_BUS_ADDRESS
export WLR_BACKENDS=headless WLR_RENDERER=pixman WLR_LIBINPUT_NO_DEVICES=1 WLR_HEADLESS_OUTPUTS=1
export GDK_BACKEND=wayland NO_AT_BRIDGE=1 HYPRLAND_INSTANCE_SIGNATURE=fixture
printf 'output * mode 1280x720\ndefault_border none\n' > "$XDG_RUNTIME_DIR/sway.conf"
sway -c "$XDG_RUNTIME_DIR/sway.conf" > "$XDG_RUNTIME_DIR/sway.log" 2>&1 &
wm=$!
cleanup() {
    if [[ -n ${keyboard:-} ]]; then
        kill "$keyboard" 2>/dev/null || :
        wait "$keyboard" || :
    fi
    kill "$wm" 2>/dev/null || :
    wait "$wm" || :
    rm -rf -- "$XDG_RUNTIME_DIR"
}
trap cleanup EXIT
timeout 10 bash -c 'until compgen -G "$XDG_RUNTIME_DIR/wayland-*" >/dev/null && compgen -G "$XDG_RUNTIME_DIR/sway-ipc*.sock" >/dev/null; do sleep .05; done' || {
    cat "$XDG_RUNTIME_DIR/sway.log"; exit 1;
}
for display in "$XDG_RUNTIME_DIR"/wayland-*; do
    if [[ -S $display ]]; then export WAYLAND_DISPLAY=${display##*/}; fi
done
: "${WAYLAND_DISPLAY:?}"
# Keep a virtual keyboard on the private seat so GTK can observe keyboard focus.
wtype -s 60000 -k Return &
keyboard=$!
timeout 40 /usr/bin/python3 - <<'PY'
import json, os, socket, subprocess as sp, threading, time
from pathlib import Path
import gi
gi.require_version('Gtk', '3.0')
from gi.repository import Gtk

# Real Wayland surface, screenshot and layer. Only the Hyprland IPC peer is synthetic.
root = Path(os.environ['XDG_RUNTIME_DIR']) / 'hypr' / 'fixture'
root.mkdir(parents=True)
(root / 'hyprland.lock').write_text(f"{os.getpid()}\n{os.environ['WAYLAND_DISPLAY']}\n")
sock = socket.socket(socket.AF_UNIX)
sock.bind(str(root / '.socket.sock'))
sock.listen()
window = dict(address='0xdead', pid=os.getpid(), mapped=True, hidden=False, workspace=dict(id=1),
              title='DO_NOT_FORWARD', monitor=0, at=[0, 0], size=[400, 240])
monitors = [dict(id=0, name='HEADLESS-1', x=0, y=0, width=1280, height=720,
                 scale=1, transform=0, dpmsStatus=True)]
session = dict(locked=True)
def serve():
    while True:
        conn, _ = sock.accept()
        with conn:
            request = conn.recv(512)
            assert request == b'[[BATCH]]j/locked;j/activewindow;j/monitors;j/cursorpos', request
            reply = [session, window, monitors, dict(x=50, y=50)]
            conn.sendall('\n\n\n'.join(map(json.dumps, reply)).encode())
threading.Thread(target=serve, daemon=True).start()

app = Gtk.Window(title='R13 focus witness')
app.set_decorated(False)
color = [0.1, 0.1, 0.1]
def draw(widget, cr):
    cr.set_source_rgb(*color)
    cr.paint()
    return True
app.connect('draw', draw)
app.show_all()

def sample(point='140,120'):
    data = sp.check_output(['grim', '-s', '1', '-t', 'ppm', '-g', point + ' 1x1', '-'])
    return tuple(data[-3:])

def pump():
    while Gtk.events_pending():
        Gtk.main_iteration_do(False)
    time.sleep(.025)

def until(check):
    end = time.monotonic() + 4
    while not check():
        assert time.monotonic() < end, 'timed out waiting for surface'
        pump()

until(app.is_active)
until(lambda: 15 < sample()[0] < 40)
base = sample()
cmd = ['target/debug/jarvis', 'screen', 'once', '--allow-capture', '--allow-highlight']
denied = sp.run(cmd, input=b'', capture_output=True, timeout=3)
assert denied.returncode and not denied.stdout and json.loads(denied.stderr) == {'error':'screen_denied'}
session['locked'] = False
def reference():
    return sp.check_output(['grim','-c','-s','1','-l','1','-g','0,0 400x240','-'])

clean = reference()
capture = sp.run(cmd[:-1], capture_output=True, timeout=6)
assert capture.returncode == 0, capture.stderr
head, _, image = capture.stdout.partition(b'\n')
assert json.loads(head)['png_bytes'] == len(image) and image == clean
assert len(capture.stderr.splitlines()) == 2
for case in ('ok', 'changed', 'replay', 'malformed'):
    clean = reference()
    with sp.Popen(cmd, stdin=sp.PIPE, stdout=sp.PIPE, stderr=sp.PIPE) as p:
        if case == 'ok':
            until(lambda: sample('2,15')[0] > 200 or p.poll() is not None)
            assert p.poll() is None, p.stderr.read()
            assert app.is_active(), 'indicator stole focus'
        line = p.stdout.readline()
        assert line, p.stderr.read()
        hdr = json.loads(line)
        assert b'DO_NOT_FORWARD' not in line and hdr['cursor'] == [50, 50]
        assert (hdr['width'], hdr['height']) == (400, 240)
        data = p.stdout.read(hdr['png_bytes'])
        assert data == clean
        if case == 'changed':
            color[0] = .7
            app.queue_draw()
            until(lambda: sample()[0] > 140)
        reply = dict(frame_id=hdr['frame_id'] if case != 'replay' else previous,
                     monitor_id=0, x=140, y=120, width=120, height=80, label='Проверка')
        previous = hdr['frame_id']
        if case == 'malformed':
            reply['command'] = 'DO_NOT_FORWARD'
        p.stdin.write(json.dumps(reply).encode())
        p.stdin.close()
        if case == 'ok':
            until(lambda: sample()[1] > 140)
            busy = sp.run(cmd, input=b'', capture_output=True, timeout=2)
            assert busy.returncode and b'screen_busy' in busy.stderr and not busy.stdout
        while p.poll() is None:
            pump()
            assert app.is_active(), 'layer stole focus'
        events = [json.loads(row) for row in p.stderr]
        assert not p.stdout.read()
        assert events[0] == {'screen':'capturing'} and events[1] == {'screen':'hidden'}, events
        if case == 'ok':
            assert p.returncode == 0 and sample() == base, events
        else:
            error = 'screen_invalid' if case == 'malformed' else 'screen_stale'
            assert p.returncode != 0 and events[-1] == {'error':error}, events
        assert len(events) == {'ok':4, 'changed':5, 'replay':3, 'malformed':3}[case], events
        print('headless screen:', case, flush=True)
PY
dbus-run-session -- bash tests/fixtures/r13_pipewire.sh

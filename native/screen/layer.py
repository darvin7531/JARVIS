"""Embedded, single-session GtkLayerShell renderer. Never receives image bytes."""
import json
import os
import sys
import time

import cairo
import gi

gi.require_version('Gtk', '3.0')
gi.require_version('Gdk', '3.0')
gi.require_version('GtkLayerShell', '0.1')
gi.require_foreign('cairo')
from gi.repository import Gdk, Gtk, GtkLayerShell as Layer


def fail(*_):
    os._exit(1)  # PyGObject would otherwise log callback failures and keep running.


sys.excepthook = fail
bounds = json.loads(sys.argv[1])
display = Gdk.Display.get_default()
if not display or not Layer.is_supported():
    fail()


def monitor():
    matches = []
    for i in range(display.get_n_monitors()):
        output = display.get_monitor(i)
        g = output.get_geometry()
        if [g.x, g.y, g.width, g.height] == bounds:
            matches.append(output)
    if len(matches) != 1:
        fail()
    return matches[0]


def text(cr, caption, x, y, limit):
    cr.select_font_face('Sans', cairo.FONT_SLANT_NORMAL, cairo.FONT_WEIGHT_BOLD)
    cr.set_font_size(15)
    width = min(limit, cr.text_extents(caption)[2] + 30)
    left = min(x, limit - width)
    cr.save()
    cr.rectangle(left, y, width, 34)
    cr.clip()
    cr.set_source_rgb(.04, .08, .14)
    cr.paint()
    cr.set_source_rgb(.98, .99, 1)
    cr.move_to(left + 14, y + 22)
    cr.show_text(caption)
    cr.restore()


def paint(cr, request):
    width, height = bounds[2:]
    if request is None:
        text(cr, 'JARVIS   /   SCREEN CAPTURE', 0, 0, width)
        cr.set_source_rgb(1, .3, .2)
        cr.rectangle(0, 0, 6, 34)
        cr.fill()
        return
    x, y, w, h = request['rect']
    cr.save()
    cr.rectangle(x, y, w, h)
    cr.clip()
    for line, color in [(10, (.02, .08, .12)), (6, (.1, .95, .88))]:
        cr.set_line_width(line)
        cr.set_source_rgb(*color)
        cr.rectangle(x, y, w, h)
        cr.stroke()
    cr.restore()
    if request['label']:
        top = y - 36 if y >= 36 else min(height - 34, y + h + 2)
        text(cr, request['label'], x, top, width)


def show(request):
    win = Gtk.Window()
    win.set_decorated(False)
    win.set_accept_focus(False)
    win.set_focus_on_map(False)
    win.set_app_paintable(True)
    win.set_visual(win.get_screen().get_rgba_visual())
    win.set_default_size(*bounds[2:])
    Layer.init_for_window(win)
    Layer.set_namespace(win, 'jarvis-screen')
    Layer.set_layer(win, Layer.Layer.OVERLAY)
    Layer.set_monitor(win, monitor())
    Layer.set_keyboard_mode(win, Layer.KeyboardMode.NONE)
    Layer.set_exclusive_zone(win, -1)
    for edge in (Layer.Edge.TOP, Layer.Edge.RIGHT, Layer.Edge.BOTTOM, Layer.Edge.LEFT):
        Layer.set_anchor(win, edge, True)
    win.input_shape_combine_region(cairo.Region())
    win.connect('map', lambda w: w.get_window().input_shape_combine_region(cairo.Region(), 0, 0))
    visible = True
    painted = False

    def draw(widget, cr):
        nonlocal painted
        if [widget.get_allocated_width(), widget.get_allocated_height()] != bounds[2:]:
            fail()
        cr.set_operator(cairo.OPERATOR_CLEAR)
        cr.paint()
        if visible:
            cr.set_operator(cairo.OPERATOR_OVER)
            paint(cr, request)
        painted = True
        return True

    def pump(seconds):
        end = time.monotonic() + seconds
        while time.monotonic() < end:
            while Gtk.events_pending():
                Gtk.main_iteration_do(False)
            time.sleep(.005)
        display.sync()
        if not painted or not win.get_mapped():
            fail()

    win.connect('draw', draw)
    win.show_all()
    pump(.55 if request is None else .12)
    if request is not None:
        os.write(1, b'+')
        pump(1.25)
    # Commit a transparent frame first, so even an animated unmap fades to nothing.
    visible = False
    painted = False
    win.queue_draw()
    pump(.1)
    win.destroy()
    display.sync()


for line in sys.stdin:
    request = json.loads(line)
    show(request)
    if request is not None:
        break
    os.write(1, b'+')

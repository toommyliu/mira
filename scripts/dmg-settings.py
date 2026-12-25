import os.path

app = defines["app"]
title_bar = 32

format = "UDZO"
files = [app]
symlinks = {"Applications": "/Applications"}
icon = os.path.join(app, "Contents/Resources/Mira.icns")
if not os.path.exists(icon):
    icon = None
background = defines["background"]

window_rect = ((200, 200), (640, 400 + title_bar))
text_size = 13
icon_locations = {os.path.basename(app): (190, 180), "Applications": (450, 180)}

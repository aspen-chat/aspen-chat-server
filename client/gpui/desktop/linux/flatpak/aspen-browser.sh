#!/bin/sh
# zypak starts Chromium's processes in Flatpak's sandboxes (see the manifest's `base`). It keeps the
# descriptor they are asked for over open by overriding `close`, which reaches Chromium inside
# libcef.so only where it is told of the library; without it Chromium's first process fails and
# every page with it.
export ZYPAK_CEF_LIBRARY_PATH=/app/aspen-gpui/libcef.so
exec zypak-wrapper /app/aspen-gpui/aspen-browser "$@"

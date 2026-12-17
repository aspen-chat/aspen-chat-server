#!/bin/sh
# The app starts its browser helper through the wrapper beside this, which runs it under zypak.
export ASPEN_BROWSER=/app/bin/aspen-browser
exec /app/aspen-gpui/aspen-gpui "$@"

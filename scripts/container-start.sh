#!/bin/sh
set -eu
# Fly and Render may mount an empty volume owned by root over the image directory.
if [ "$(id -u)" = 0 ]; then
    case "${DATABASE_URL:-}" in
        ''|sqlite:*)
            mkdir -p "${DATA_DIR:-/app/data}"
            chown 65532:65532 "${DATA_DIR:-/app/data}"
            ;;
    esac
    exec setpriv --reuid=65532 --regid=65532 --clear-groups --no-new-privs /usr/local/bin/lune "$@"
fi
exec /usr/local/bin/lune "$@"

#!/bin/sh
set -eu
umask 077
printf '%s\n' 'v13: entrypoint started'
# Only this candidate's dedicated mount. Never chown or mount a legacy state.
test "${V12_STATE_DIR:-}" = /data/v12
test ! -L /data/v12
mkdir -p /data/v12
chown copilot:copilot /data/v12
chmod 0700 /data/v12
printf '%s\n' 'v13: volume permissions ready; starting binary'
exec gosu copilot /usr/local/bin/wacopilot-native "$@"

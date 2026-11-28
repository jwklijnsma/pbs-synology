#!/bin/sh
# DSM web UI backend: forwards one JSON request to the PBS Agent daemon.
# The daemon checks the caller's DSM session (administrators only).
PKG_DIR=/var/packages/PBSAgent/target
. "$PKG_DIR/etc/env.sh"
exec "$PKG_DIR/bin/pbs-agent" cgi

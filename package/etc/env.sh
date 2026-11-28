# Sourced by the package scripts and ui/api.cgi: where config, state, logs
# and the API socket live. DSM 7: $SYNOPKG_PKGVAR. DSM 6: the package etc dir.
if [ -n "${SYNOPKG_PKGVAR}" ]; then
    PBS_AGENT_DATA_DIR="${SYNOPKG_PKGVAR}"
elif [ -d /var/packages/PBSAgent/var ]; then
    PBS_AGENT_DATA_DIR=/var/packages/PBSAgent/var
else
    PBS_AGENT_DATA_DIR=/var/packages/PBSAgent/etc
fi
export PBS_AGENT_DATA_DIR

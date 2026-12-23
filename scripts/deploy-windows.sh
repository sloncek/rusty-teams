#!/usr/bin/env bash
# Legacy entry point; local builds are not accepted by the signed release updater.
printf '%s\n' 'Local Windows staging is no longer supported. Run the built teams.exe directly, or install a signed release.' >&2
exit 1

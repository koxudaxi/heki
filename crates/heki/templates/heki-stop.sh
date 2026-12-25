#!/bin/sh
set -- {arguments}
cd "${CLAUDE_PROJECT_DIR}" || exit 0
input=$(cat)
case $input in
  *'"stop_hook_active":true'* | *'"stop_hook_active": true'*) exit 0 ;;
esac
if command -v heki >/dev/null 2>&1; then
  set -- heki "$@"
elif command -v uvx >/dev/null 2>&1; then
  set -- uvx heki=={version} "$@"
else
  echo "heki checked nothing: neither heki nor uvx is on the path" >&2
  exit 1   # shown to you, and the turn ends
fi
report=$("$@" 2>&1) && exit 0
echo "heki check did not pass"
printf '%s\n' "$report" >&2
exit 2   # sent to the agent

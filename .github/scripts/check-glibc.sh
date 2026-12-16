#!/usr/bin/env bash
# Fails when a Linux binary needs a newer glibc than the one we promise.
#
#   check-glibc.sh 2.35 path/to/binary [more binaries]
#
# Weak symbols are left out: the program starts without them.
set -euo pipefail

max="$1"
shift
failed=0

for binary in "$@"; do
  symbols="$(objdump -T "${binary}")"
  needed="$(awk '/\*UND\*/ && $2 != "w"' <<<"${symbols}" \
    | grep -oE 'GLIBC_[0-9]+(\.[0-9]+)+' | sed 's/^GLIBC_//' | sort -Vu | tail -n 1)"
  if [ -z "${needed}" ]; then
    echo "::error::Could not read the glibc version of ${binary}"
    failed=1
  elif [ "$(printf '%s\n' "${needed}" "${max}" | sort -V | tail -n 1)" != "${max}" ]; then
    echo "::error::${binary} needs glibc ${needed}, newer than ${max}"
    failed=1
  else
    echo "${binary} needs glibc ${needed} (limit ${max})"
  fi
done

exit "${failed}"

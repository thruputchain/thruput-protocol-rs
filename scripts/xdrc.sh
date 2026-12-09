# shellcheck shell=bash

# The XDR compiler that generates this repository's sources:
# thruput-xdr-codegen from crates.io, at a pinned version. Sourced by
# generate.sh.
#
# To move to a newer release, change XDRC_VERSION, run scripts/generate.sh,
# and commit the regenerated sources with it. Keep it at the thruput-xdrs
# version in Cargo.toml: the generated code is written against the xdrs API
# of the same release.

XDRC_VERSION=0.19.2

# Prints the path to the pinned compiler, installing it on first use into a
# cache keyed by the version.
xdrc_install() {
  local cache="${XDRC_CACHE:-${XDG_CACHE_HOME:-$HOME/.cache}/thruput-protocol-rs/xdrc}"
  local root="${cache}/${XDRC_VERSION}"
  if [[ ! -x "${root}/bin/thruput-xdr-codegen" ]]; then
    echo "-- Installing thruput-xdr-codegen ${XDRC_VERSION} --" >&2
    cargo install --quiet --locked --root "${root}" \
      "thruput-xdr-codegen@${XDRC_VERSION}" --bin thruput-xdr-codegen >&2 || return 1
  fi
  printf '%s\n' "${root}/bin/thruput-xdr-codegen"
}

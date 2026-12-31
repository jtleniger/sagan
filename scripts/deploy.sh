#!/usr/bin/env bash
#
# Build sagan for the Pi on this machine, then install it as a systemd service
# on the Pi. The first deploy creates the user, data directories, environment
# file, and unit. Later deploys replace only the release files and restart the
# service; the database, captures, logs, and environment file stay in place.
set -euo pipefail

repo_root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
target=
public_host=
control_dir=
local_stage=
remote_stage=

usage() {
  cat <<'EOF'
Usage: scripts/deploy.sh [user@host]

Build sagan locally and deploy it to user@host over SSH. The host can also be
set with DEPLOY_HOST. The argument wins.

Environment:
  DEPLOY_HOST      SSH target used when no argument is given
  DEPLOY_HOSTNAME  Host name or IP written to HOST in a new environment file.
                   Default: the host part of the SSH target.
  DEPLOY_TARGET    Rust target triple. Default: detected from uname -m on the Pi.

The first deploy creates /etc/sagan/sagan.env with generated secrets. Later
deploys keep that file. Edit it on the Pi and run this script to apply changes.

Local requirements: bash, ssh, tar, git, Rust, cargo-zigbuild, and zig on PATH.
The Pi needs SSH access and sudo. It does not need Rust or a compiler.
EOF
}

die() {
  printf 'deploy: %s\n' "$*" >&2
  exit 1
}

log() {
  printf 'deploy: %s\n' "$*" >&2
}

ssh_mux() {
  ssh -o ControlMaster=auto -o "ControlPath=$control_dir/ssh" "$target" "$@"
}

cleanup() {
  local status=$?
  if [ -n "$remote_stage" ] && [ -n "$control_dir" ] && [ -S "$control_dir/ssh" ]; then
    ssh_mux "rm -rf -- '$remote_stage'" >/dev/null 2>&1 || true
  fi
  if [ -n "$control_dir" ] && [ -S "$control_dir/ssh" ]; then
    ssh -o "ControlPath=$control_dir/ssh" -O exit "$target" >/dev/null 2>&1 || true
  fi
  if [ -n "$local_stage" ]; then
    rm -rf -- "$local_stage" || true
  fi
  if [ -n "$control_dir" ]; then
    rm -rf -- "$control_dir" || true
  fi
  exit "$status"
}

if [ "$#" -gt 1 ]; then
  usage >&2
  exit 2
fi
if [ "$#" -eq 1 ]; then
  case "$1" in
    -h|--help)
      usage
      exit 0
      ;;
    -*)
      die "unknown option: $1"
      ;;
    *)
      target=$1
      ;;
  esac
fi
target=${target:-${DEPLOY_HOST:-}}
if [ -z "$target" ]; then
  usage >&2
  exit 2
fi
case "$target" in
  -*|*[[:space:]]*)
    die "SSH target must not start with '-' or contain whitespace"
    ;;
esac

public_host=${DEPLOY_HOSTNAME:-${target#*@}}
if [[ ! "$public_host" =~ ^[][A-Za-z0-9._:-]+$ ]]; then
  die "DEPLOY_HOSTNAME may contain only letters, digits, '.', '_', ':', '[', ']', and '-'"
fi

for tool in ssh tar cargo cargo-zigbuild zig; do
  if ! command -v "$tool" >/dev/null 2>&1; then
    case "$tool" in
      cargo-zigbuild)
        die "missing cargo-zigbuild; install it with: cargo install cargo-zigbuild"
        ;;
      zig)
        die "missing zig on PATH; install it from https://ziglang.org/download/"
        ;;
      *)
        die "missing '$tool' on PATH"
        ;;
    esac
  fi
done

for file in config/production.yaml config/imx708.json config/imx708-pisp.json \
  config/imx708-live.json config/imx708-pisp-live.json deploy/install.sh deploy/sagan.service; do
  if [ ! -f "$repo_root/$file" ]; then
    die "missing $repo_root/$file"
  fi
done

control_dir=$(mktemp -d "${TMPDIR:-/tmp}/sagan-deploy.XXXXXX")
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

log "connecting to $target; SSH can ask for a password or key passphrase"
ssh -o ControlMaster=yes -o "ControlPath=$control_dir/ssh" -o ControlPersist=no \
  -o ServerAliveInterval=15 -o ServerAliveCountMax=3 -fN "$target"

remote_os=$(ssh_mux 'uname -s')
if [ "$remote_os" != Linux ]; then
  die "target runs $remote_os, not Linux"
fi
# dpkg reports the userland architecture. A 32-bit Pi OS userland can run on
# an arm64 kernel, and the 64-bit binary would not find its loader there.
remote_arch=$(ssh_mux 'dpkg --print-architecture 2>/dev/null || uname -m')

if [ -n "${DEPLOY_TARGET:-}" ]; then
  target_triple=$DEPLOY_TARGET
else
  case "$remote_arch" in
    arm64|aarch64)
      target_triple=aarch64-unknown-linux-gnu
      ;;
    armhf|armv7l|armv7*)
      target_triple=armv7-unknown-linux-gnueabihf
      ;;
    armv6l)
      target_triple=arm-unknown-linux-gnueabihf
      ;;
    x86_64|amd64)
      target_triple=x86_64-unknown-linux-gnu
      ;;
    *)
      die "unsupported architecture '$remote_arch'; set DEPLOY_TARGET to a Rust target triple"
      ;;
  esac
fi

if command -v rustup >/dev/null 2>&1; then
  if ! rustup target list --installed 2>/dev/null | grep -Fxq "$target_triple"; then
    log "installing Rust target $target_triple"
    rustup target add "$target_triple"
  fi
fi

build_sha=$(git -C "$repo_root" rev-parse --short=12 HEAD 2>/dev/null || printf 'unknown')
if [ -n "$(git -C "$repo_root" status --porcelain 2>/dev/null)" ]; then
  build_sha="$build_sha-dirty"
fi

log "building sagan-cli for $target_triple"
(
  cd "$repo_root"
  BUILD_SHA="$build_sha" cargo zigbuild --locked --release --bin sagan-cli \
    --target "$target_triple"
)

target_dir=${CARGO_TARGET_DIR:-$repo_root/target}
case "$target_dir" in
  /*) ;;
  *) target_dir="$repo_root/$target_dir" ;;
esac
binary=$target_dir/$target_triple/release/sagan-cli
if [ ! -x "$binary" ]; then
  die "build did not produce $binary"
fi

local_stage=$(mktemp -d "${TMPDIR:-/tmp}/sagan-stage.XXXXXX")
install -m 0755 "$binary" "$local_stage/sagan"
cp -R -- "$repo_root/assets" "$local_stage/assets"
install -m 0644 "$repo_root/config/production.yaml" "$local_stage/production.yaml"
install -m 0644 "$repo_root/config/imx708.json" "$local_stage/imx708.json"
install -m 0644 "$repo_root/config/imx708-pisp.json" "$local_stage/imx708-pisp.json"
install -m 0644 "$repo_root/config/imx708-live.json" "$local_stage/imx708-live.json"
install -m 0644 "$repo_root/config/imx708-pisp-live.json" "$local_stage/imx708-pisp-live.json"
install -m 0644 "$repo_root/deploy/sagan.service" "$local_stage/sagan.service"
install -m 0755 "$repo_root/deploy/install.sh" "$local_stage/install.sh"

remote_stage=$(ssh_mux 'mktemp -d /tmp/sagan-deploy.XXXXXX')
if [[ ! "$remote_stage" =~ ^/tmp/sagan-deploy\.[A-Za-z0-9]+$ ]]; then
  die "unexpected remote staging path: $remote_stage"
fi

log "uploading the release to $target:$remote_stage"
tar -C "$local_stage" -cf - . | ssh_mux "tar -C '$remote_stage' -xf -"

remote_uid=$(ssh_mux 'id -u')
install_command="bash '$remote_stage/install.sh' '$remote_stage' '$public_host'"
if [ "$remote_uid" != 0 ]; then
  install_command="sudo $install_command"
fi

log "installing on $target; sudo can ask for a password"
if [ -t 0 ] && [ -t 1 ]; then
  ssh -t -o ControlMaster=auto -o "ControlPath=$control_dir/ssh" \
    "$target" "$install_command"
else
  ssh_mux "$install_command"
fi

ssh_mux "rm -rf -- '$remote_stage'" || true
remote_stage=
log "deployed to $target"

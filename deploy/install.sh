#!/usr/bin/env bash
#
# Install a staged sagan release on the Pi. scripts/deploy.sh uploads the
# release and runs this file as root. Every step can run again without changing
# data that already exists.
set -euo pipefail

if [ "$(id -u)" -ne 0 ]; then
  echo "install.sh must run as root" >&2
  exit 1
fi

if [ "$#" -ne 2 ]; then
  echo "usage: install.sh STAGE PUBLIC_HOST" >&2
  exit 2
fi

stage=$1
public_host=$2

app_dir=/opt/sagan
data_dir=/var/lib/sagan
env_dir=/etc/sagan
env_file=$env_dir/sagan.env
unit_file=/etc/systemd/system/sagan.service

temps=()
cleanup() {
  local file
  for file in "${temps[@]}"; do
    rm -f -- "$file"
  done
}
trap cleanup EXIT

install_file() {
  local source=$1
  local dest=$2
  local mode=$3
  local tmp

  tmp=$(mktemp "${dest}.XXXXXX")
  temps+=("$tmp")
  install -m "$mode" -o root -g root "$source" "$tmp"
  mv -f -- "$tmp" "$dest"
}

# The service runs as its own unprivileged user. Membership in the hardware
# groups is what lets the fan, sensor, and camera drivers reach their devices.
if ! getent group sagan >/dev/null; then
  groupadd --system sagan
fi
if ! id -u sagan >/dev/null 2>&1; then
  useradd --system --gid sagan --home-dir "$data_dir" --no-create-home \
    --shell /usr/sbin/nologin sagan
fi
for group in video render i2c gpio spi dialout; do
  if getent group "$group" >/dev/null; then
    usermod -aG "$group" sagan
  fi
done

install -d -m 0755 -o root -g root "$app_dir" "$app_dir/config"
install -d -m 0750 -o sagan -g sagan "$data_dir" "$data_dir/captures" "$data_dir/logs"
install -d -m 0750 -o root -g sagan "$env_dir"
chown root:root "$app_dir" "$app_dir/config"
chmod 0755 "$app_dir" "$app_dir/config"
chown sagan:sagan "$data_dir" "$data_dir/captures" "$data_dir/logs"
chmod 0750 "$data_dir" "$data_dir/captures" "$data_dir/logs"
chown root:sagan "$env_dir"
chmod 0750 "$env_dir"

# Create the environment file once. A redeploy must keep the JWT secret so
# existing login sessions stay valid, and must keep any values the operator
# edited by hand.
if [ ! -e "$env_file" ]; then
  secret=$(od -An -N32 -tx1 /dev/urandom | tr -d ' \n')
  mail_password=$(od -An -N16 -tx1 /dev/urandom | tr -d ' \n')
  tmp=$(mktemp "$env_dir/.sagan.env.XXXXXX")
  temps+=("$tmp")
  cat > "$tmp" <<EOF
# Created by scripts/deploy.sh on the first deploy. Later deploys keep this file.
# Edit values, then run scripts/deploy.sh again to restart the service.
DATABASE_URL=sqlite://$data_dir/sagan.sqlite?mode=rwc
JWT_SECRET=$secret
HOST=http://$public_host
LOG_DIR=$data_dir/logs
CAPTURE_DIR=$data_dir/captures
PORT=5150
# sagan does not send mail yet. Replace these when it does.
MAILER_HOST=localhost
MAILER_USER=sagan
MAILER_PASSWORD=$mail_password
EOF
  chown root:sagan "$tmp"
  chmod 0640 "$tmp"
  mv -f -- "$tmp" "$env_file"
fi
chown root:sagan "$env_file"
chmod 0640 "$env_file"

# The binary is replaced by rename. A running process keeps the old inode and
# the next start uses the new file, so installing does not hit "Text file busy".
install_file "$stage/sagan" "$app_dir/sagan" 0755
install_file "$stage/production.yaml" "$app_dir/config/production.yaml" 0644
install_file "$stage/imx708.json" "$app_dir/config/imx708.json" 0644
install_file "$stage/imx708-pisp.json" "$app_dir/config/imx708-pisp.json" 0644
install_file "$stage/imx708-live.json" "$app_dir/config/imx708-live.json" 0644
install_file "$stage/imx708-pisp-live.json" "$app_dir/config/imx708-pisp-live.json" 0644

# Replace the asset tree as a unit, so a deleted template does not survive a
# deploy. The old process is still serving requests, so keep the gap between
# the two renames as small as possible.
assets_next=$app_dir/.assets.next
assets_old=$app_dir/.assets.old
rm -rf -- "$assets_next" "$assets_old"
cp -a -- "$stage/assets" "$assets_next"
chown -R root:root "$assets_next"
chmod -R u=rwX,go=rX "$assets_next"
if [ -d "$app_dir/assets" ]; then
  mv -- "$app_dir/assets" "$assets_old"
fi
mv -- "$assets_next" "$app_dir/assets"
rm -rf -- "$assets_old"

install_file "$stage/sagan.service" "$unit_file" 0644
systemctl daemon-reload
systemctl enable sagan >/dev/null

if ! systemctl restart sagan; then
  echo "sagan failed to start" >&2
  systemctl --no-pager --full status sagan >&2 || true
  journalctl --no-pager -u sagan -n 60 >&2 || true
  exit 1
fi

port=$(sed -n 's/^PORT=//p' "$env_file" | tail -n 1)
port=${port:-5150}

# A bash /dev/tcp request avoids adding curl to Raspberry Pi OS Lite. GET /login
# returns 200 without a session, so it proves the server and view engine are up.
health_check() {
  timeout 2 bash -c '
    exec 3<>"/dev/tcp/127.0.0.1/$1" || exit 1
    printf "GET /login HTTP/1.0\r\nHost: localhost\r\n\r\n" >&3
    IFS= read -r status <&3 || exit 1
    case "$status" in *" 200 "*) exit 0 ;; *) exit 1 ;; esac
  ' _ "$port"
}

healthy=false
for _ in $(seq 1 30); do
  if systemctl is-active --quiet sagan && health_check; then
    healthy=true
    break
  fi
  sleep 1
done

if [ "$healthy" != true ]; then
  echo "sagan did not answer on 127.0.0.1:$port" >&2
  systemctl --no-pager --full status sagan >&2 || true
  journalctl --no-pager -u sagan -n 60 >&2 || true
  exit 1
fi

echo "sagan is active: http://$public_host:$port/"
echo "environment file: $env_file (kept across deploys)"

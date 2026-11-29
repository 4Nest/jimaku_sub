#!/bin/sh
set -eu

if [ -z "${PROXY_SUBSCRIPTION_URL:-}" ]; then
  echo "ERROR: PROXY_SUBSCRIPTION_URL is required" >&2
  exit 1
fi

JP_FILTER="${PROXY_JP_FILTER:-日本|JP|Tokyo|Osaka|東京|大阪}"
mkdir -p /root/.config/mihomo/providers

awk -v url="$PROXY_SUBSCRIPTION_URL" -v flt="$JP_FILTER" '{
  gsub("__PROXY_SUBSCRIPTION_URL__", url);
  gsub("__PROXY_JP_FILTER__", flt);
  print;
}' /etc/mihomo/config.template.yaml > /root/.config/mihomo/config.yaml

exec /mihomo -d /root/.config/mihomo

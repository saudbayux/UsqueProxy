#!/system/bin/sh
[ "$#" -eq 0 ] || exit 2
cd "${0%/*}" || exit 1
[ -x "$PWD/bin/netproxyd" ] || exit 1
# Usque WARP 无头守护进程：为 sing-box 提供本地 SOCKS5 出站（127.0.0.1:10808）
if [ -x "$PWD/bin/usque-proxyd" ]; then
  "$PWD/bin/usque-proxyd" run </dev/null >/dev/null 2>&1 &
fi
NETPROXY_START=boot "$PWD/bin/netproxyd" </dev/null >/dev/null 2>&1 &

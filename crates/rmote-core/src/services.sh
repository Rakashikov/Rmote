export LC_ALL=C PATH="$PATH:/usr/sbin:/sbin"
exec 2>/dev/null
s() { printf '\n@%s\n' "$1"; }
s services; systemctl show '*.service' --no-pager -p Id,Description,LoadState,ActiveState,SubState,MemoryCurrent,NRestarts,UnitFileState,ActiveEnterTimestamp | sed 's/^$/--/'
s errors; journalctl -p err -n 20 --no-pager -o short-iso | cut -c1-400

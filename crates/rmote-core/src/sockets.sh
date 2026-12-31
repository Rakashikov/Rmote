export LC_ALL=C PATH="$PATH:/usr/sbin:/sbin"
exec 2>/dev/null
s() { printf '\n@%s\n' "$1"; }
s listening; ss -Hltunp | head -n 300 | cut -c1-300
s connections; ss -Htan | awk '{n[$1]++; if ($1 == "ESTAB") {p = $5; sub(/:[0-9]+$/, "", p); m[p]++}} END {for (i in n) print "state", n[i], i; for (i in m) print "peer", m[i], i}' | sort -k1,1 -k2,2nr | awk '$1 != "peer" || c++ < 20'
s addresses; ip -o addr | awk '{print $2, $4}'
s cards; for one in /sys/class/net/*; do echo "${one##*/} $(cat "$one/operstate") $(cat "$one/speed")"; done

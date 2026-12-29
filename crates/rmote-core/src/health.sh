export LC_ALL=C PATH="$PATH:/usr/sbin:/sbin"
s() { printf '\n@%s\n' "$1"; }
exec 2>/dev/null
s system; sed -n 's/^PRETTY_NAME=//p' /etc/os-release
s kernel; uname -srm
s up; cat /proc/uptime
s load; cat /proc/loadavg
s cores; grep -c '^processor' /proc/cpuinfo
s memory; cat /proc/meminfo
s time; date +%s
s restart; [ -e /var/run/reboot-required ] && echo yes
s updates; cat /var/lib/update-notifier/updates-available
s users; who | wc -l
s address; hostname -I
s processor; sed -n 's/^model name[^:]*: //p' /proc/cpuinfo | head -n 1
s machine; systemd-detect-virt
s clock; date '+%a %d %b %H:%M %Z'
s last; last -w -n 5 "$(id -un)"
s busy; ps -eo pcpu,comm --sort=-pcpu | head -n 9
s heavy; ps -eo rss,comm --sort=-rss | head -n 5
s ports; ss -Hltn
s expiry; chage -l "$(id -un)"
s failed; systemctl --failed --no-legend --plain --no-pager
s disks; df -klP
s nodes; df -ilP
s wrong; [ "$(id -u)" = 0 ] && lastb -s yesterday | grep -c ' '
s containers; command -v docker >/dev/null && n=$(docker ps -q) && printf '%s' "$n" | grep -c .
s end

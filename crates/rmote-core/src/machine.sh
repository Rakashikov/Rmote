export LC_ALL=C PATH="$PATH:/usr/sbin:/sbin"
exec 2>/dev/null
s() { printf '\n@%s\n' "$1"; }
s name; uname -n
s system; sed -n 's/^PRETTY_NAME=//p' /etc/os-release
s kernel; uname -srv
s kind; uname -m
s began; uptime -s
s clock; date '+%a %d %b %Y %H:%M:%S %Z'
s zone; timedatectl show | grep -E '^(Timezone|NTPSynchronized)='
s restart; [ -e /var/run/reboot-required ] && echo yes
s updates; head -n 6 /var/lib/update-notifier/updates-available
s virtual; systemd-detect-virt
s vendor; cat /sys/class/dmi/id/sys_vendor
s model; cat /sys/class/dmi/id/product_name
s bios; cat /sys/class/dmi/id/bios_version
s cpu; lscpu
s cards; lspci | grep -iE 'vga|3d controller|display' | cut -d: -f3-
s gpus; command -v nvidia-smi >/dev/null && nvidia-smi --query-gpu=name,utilization.gpu,memory.used,memory.total,temperature.gpu --format=csv,noheader,nounits
s drives; lsblk -dnbP -o NAME,MODEL,SIZE,ROTA
s packages; { dpkg-query -f '.\n' -W || rpm -qa || apk info; } | wc -l
s last; last -w -n 12 | grep -v '^wtmp'
s refused; [ "$(id -u)" = 0 ] && lastb -s yesterday | grep -c ' '

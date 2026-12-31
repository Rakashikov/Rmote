export LC_ALL=C PATH="$PATH:/usr/sbin:/sbin"
exec 2>/dev/null
s() { printf '\n@%s\n' "$1"; }
fast() {
s units; echo "$units"
s up; cat /proc/uptime
s stat; grep -v '^softirq' /proc/stat | cut -c1-160
s load; cat /proc/loadavg
s memory; cat /proc/meminfo
s swapping; grep -E '^(pswpin|pswpout|pgmajfault|oom_kill) ' /proc/vmstat
s net; cat /proc/net/dev
s cards; for one in /sys/class/net/*/device; do one=${one%/device}; [ -e "$one/device" ] && echo "${one##*/}"; done
s tcp; grep '^Tcp:' /proc/net/snmp
s drives; grep -vE ' (loop|ram|sr|fd|zram)[0-9]+ ' /proc/diskstats
s pressure; grep some /proc/pressure/cpu /proc/pressure/memory /proc/pressure/io
s files; cat /proc/sys/fs/file-nr
}
rooms() {
s rooms; echo yes
s disks; said=$(df -klP); [ -n "$said" ] || said=$(df -kP); echo "$said"
s nodes; said=$(df -ilP); [ -n "$said" ] || said=$(df -iP); echo "$said"
s mounts; grep '^/dev/' /proc/mounts | cut -d' ' -f1-4 | cut -c1-300
s who; who -u || who
s me; id -un
s root; [ "$(id -u)" = 0 ] && echo yes
}
programs() {
s self; echo $$
s speed; cat /sys/devices/system/cpu/cpu[0-9]*/cpufreq/scaling_cur_freq || sed -n 's/^cpu MHz[^:]*: /MHz /p' /proc/cpuinfo
s heat
for one in /sys/class/hwmon/hwmon*/temp*_input; do
[ -r "$one" ] && echo "$(cat "$one") $(cat "${one%/*}/name") $(cat "${one%_input}_label")"
done
for one in /sys/class/thermal/thermal_zone*; do
[ -r "$one/temp" ] && echo "$(cat "$one/temp") $(cat "$one/type")"
done
s programs; echo yes
s states; cat /proc/[0-9]*/stat
s commands; { ps -ewwo pid=,user:32=,args= || ps -o pid,user,args; } | cut -c1-400
}
serve() {
units=$(getconf CLK_TCK; getconf PAGESIZE)
s ready; s end
while read -r what; do
fast </dev/null
case $what in *r*) rooms </dev/null;; esac
case $what in *p*) programs </dev/null;; esac
s end
done
}
serve; exit

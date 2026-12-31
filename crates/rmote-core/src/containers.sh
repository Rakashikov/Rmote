export LC_ALL=C PATH="$PATH:/usr/sbin:/sbin:/snap/bin"
s() { printf '\n@%s\n' "$1"; }
for tool in docker podman; do command -v $tool >/dev/null 2>&1 && break; tool=; done
[ -n "$tool" ] || { s none; echo yes; exit; }
s tool; echo $tool
t=$(printf '\t|')
said=$($tool ps -a --format "{{.ID}}$t{{.Names}}$t{{.Image}}$t{{.Status}}$t{{.Ports}}" 2>&1) && s all || s problem
printf '%s\n' "$said" | head -n 300 | cut -c1-500
s use; $tool stats --no-stream --format "{{.ID}}$t{{.CPUPerc}}$t{{.MemUsage}}$t{{.NetIO}}" 2>/dev/null

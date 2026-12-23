# shellcheck shell=sh disable=SC2086
# ($su, $engine, $to and the file lists are split into words on purpose.)
#
# rounds probe. It only reads: nothing on the machine is changed.
#
# rounds sends this script over ssh (or runs it here, for this computer) and
# reads one section per check. It is plain POSIX sh, for Linux and macOS.
# Lines inside a section are `key=value` or `kind|field|field...`.
#
# sudo is used only with -n (never prompts), only to read, and only when a
# file that matters can't be read otherwise.

export LC_ALL=C
PATH="$PATH:/usr/sbin:/sbin:/usr/local/sbin:/usr/local/bin:/opt/homebrew/bin"
export PATH
export HOMEBREW_NO_AUTO_UPDATE=1
have() { command -v "$1" >/dev/null 2>&1; }
os=$(uname -s)
# newest <%Y or %Z> <file>...: when the newest of them last changed, as Unix
# time. %Z is when it was written here, for files that keep the server's date.
newest() { fmt=$1; shift; stat -c "$fmt" "$@" 2>/dev/null | sort -n | tail -1; }

echo "@@os"
echo "kernel=$os"
echo "release=$(uname -r)"
echo "host=$(uname -n)"
echo "now=$(date +%s)"
echo "uid=$(id -u)"
for c in sudo doas apt-get dnf pacman apk brew journalctl docker podman certbot openssl; do
    have "$c" && echo "has=$c"
done
# systemctl can be there without systemd running (in most containers).
have systemctl && [ -d /run/systemd/system ] && echo "has=systemctl"
if [ "$os" = Darwin ]; then
    echo "id=macos"
    echo "pretty=macOS $(sw_vers -productVersion 2>/dev/null)"
    echo "boot=$(sysctl -n kern.boottime 2>/dev/null | sed 's/.*sec = \([0-9]*\).*/\1/')"
elif [ -r /etc/os-release ]; then
    sed -n 's/^ID=/id=/p; s/^ID_LIKE=/like=/p; s/^PRETTY_NAME=/pretty=/p' /etc/os-release | tr -d '"'
    if [ -r /proc/uptime ]; then
        echo "boot=$(( $(date +%s) - $(cut -d. -f1 /proc/uptime) ))"
    fi
fi

echo "@@disk"
df -P -k -l 2>/dev/null | sed 1d
# Read-only ones (a mounted disk image, an install disc) are full by nature.
echo "@@readonly"
if [ -r /proc/mounts ]; then
    awk '$4 ~ /^ro(,|$)/ && $2 !~ /^\/(sys|proc|run)(\/|$)/ { print $2 }' /proc/mounts | sed 's/\\040/ /g'
else
    mount 2>/dev/null | sed -n 's/^.* on \(\/.*\) (.*read-only.*$/\1/p'
fi

echo "@@updates"
# fetched: when the package lists were last refreshed. nolist: there are none,
# so no news about updates isn't good news.
if have apt-get; then
    # apt touches the folder itself only when a list changed, partial/ always.
    echo "fetched|apt|$(newest %Y /var/lib/apt/periodic/update-success-stamp /var/lib/apt/lists /var/lib/apt/lists/partial)"
    find /var/lib/apt/lists -name '*_*' 2>/dev/null | grep -q . || echo "nolist|apt"
    apt-get -s -o Debug::NoLocking=1 --with-new-pkgs upgrade 2>/dev/null |
        sed -n 's/^Inst \([^ ]*\) .*(\([^)]*\)).*/pkg|apt|\1|\2/p'
elif have dnf; then
    # 100 means updates are waiting, 0 none, 1 that it couldn't tell.
    found=$(dnf -q -C check-update 2>/dev/null)
    [ $? -eq 1 ] && echo "nolist|dnf"
    echo "fetched|dnf|$(newest %Z /var/cache/dnf/*/repodata/repomd.xml /var/cache/libdnf5/*/repodata/repomd.xml)"
    printf '%s\n' "$found" | awk '/^Obsoleting/ { exit } NF == 3 && $1 ~ /\./ { print "pkg|dnf|" $1 "|" $3 }'
    # Which column holds the package depends on the version of dnf.
    dnf -q -C updateinfo list --security 2>/dev/null | awk '{
        for (i = 1; i <= NF; i++)
            if ($i ~ /\.(x86_64|aarch64|noarch|i686|armv7hl|ppc64le|s390x|riscv64)$/ && !seen[$i]++) print "sec|dnf|" $i
    }'
elif have pacman; then
    if have checkupdates; then
        checkupdates 2>/dev/null | awk '{ print "pkg|pacman|" $1 "|" $4 }'
    else
        lists=$(newest %Z /var/lib/pacman/sync/*.db)
        if [ -n "$lists" ]; then echo "fetched|pacman|$lists"; else echo "nolist|pacman"; fi
        pacman -Qu 2>/dev/null | awk '!/\[ignored\]/ { print "pkg|pacman|" $1 "|" $4 }'
    fi
elif have apk; then
    # It complains about each list that isn't there.
    apk -u list 2>&1 >/dev/null | grep -q 'No such file' && echo "nolist|apk"
    apk -u list 2>/dev/null | awk '{ print "pkg|apk|" $1 "|" }'
fi
if [ "$os" = Darwin ]; then
    defaults read /Library/Preferences/com.apple.SoftwareUpdate RecommendedUpdates 2>/dev/null |
        sed -n 's/^[[:space:]]*"Display Name" = "*\([^";]*\)"*;$/pkg|softwareupdate|\1|/p'
fi
if have brew && [ "$(id -u)" != 0 ]; then
    brew outdated --quiet 2>/dev/null | awk '{ print "pkg|brew|" $1 "|" }'
fi

echo "@@reboot"
if [ -f /var/run/reboot-required ]; then
    echo "needed=yes"
    if [ -r /var/run/reboot-required.pkgs ]; then
        sort -u /var/run/reboot-required.pkgs | head -5 | sed 's/^/why=/'
    fi
elif have needs-restarting; then
    needs-restarting -r >/dev/null 2>&1
    if [ $? -eq 1 ]; then
        echo "needed=yes"
        echo "why=core libraries or the kernel were updated"
    fi
elif [ "$os" = Linux ] && [ -n "$(ls /lib/modules 2>/dev/null)" ]; then
    run=$(uname -r)
    # The newest kernel installed of the kind that's running: a Raspberry Pi
    # has one for each model. 6.1.0-28-cloud-amd64 is a cloud-amd64.
    kind() { printf '%s\n' "$1" | sed 's/^[0-9][^-]*-\([0-9][0-9]*-\)*//'; }
    this=$(kind "$run")
    if have rpm; then
        new=$(rpm -q --last kernel-core 2>/dev/null | sed -n '1s/^kernel-core-\([^ ]*\) .*/\1/p')
    else
        new=$(for k in /boot/vmlinuz-*; do
            v=${k#/boot/vmlinuz-}
            [ "$(kind "$v")" = "$this" ] && [ -d "/lib/modules/$v" ] && echo "$v"
        done | sort -V 2>/dev/null | tail -1)
    fi
    if [ ! -d "/lib/modules/$run" ] && [ ! -d "/usr/lib/modules/$run" ]; then
        echo "needed=yes"
        echo "why=the running kernel $run was replaced by an update"
    elif [ -n "$new" ] && [ "$new" != "$run" ] && [ -d "/lib/modules/$new" ]; then
        echo "needed=yes"
        echo "why=kernel $new is installed, $run is running"
    fi
fi

echo "@@services"
if have systemctl && [ -d /run/systemd/system ]; then
    systemctl list-units --failed --no-legend --plain --no-pager 2>/dev/null |
        awk 'NF >= 4 { d = ""; for (i = 5; i <= NF; i++) d = d (i > 5 ? " " : "") $i; print "svc|failed|" $1 "|" d }'
    systemctl list-units --all --state=auto-restart --no-legend --plain --no-pager 2>/dev/null |
        awk 'NF >= 4 { d = ""; for (i = 5; i <= NF; i++) d = d (i > 5 ? " " : "") $i; print "svc|restarting|" $1 "|" d }'
fi
if have brew && [ "$(id -u)" != 0 ]; then
    brew services list 2>/dev/null | awk 'NR > 1 && $2 == "error" { print "svc|brew|" $1 "|exited with an error" }'
fi

echo "@@containers"
engine=""
if have docker; then
    if docker ps -q >/dev/null 2>&1; then
        engine=docker
    elif docker ps -q 2>&1 | grep -qi 'permission denied'; then
        if sudo -n docker ps -q >/dev/null 2>&1; then
            engine="sudo -n docker"
        else
            echo "access=denied"
        fi
    else
        echo "access=stopped"
    fi
elif have podman; then
    engine=podman
fi
if [ -n "$engine" ]; then
    echo "engine=$engine"
    $engine ps -a --format '{{.Names}}|{{.State}}|{{.Status}}|{{.Image}}' 2>/dev/null | head -200 | sed 's/^/ctr|/'
fi

echo "@@certs"
# cert <where> <what openssl says>: its end, its subject and its start.
cert() {
    end=$(printf '%s\n' "$2" | sed -n 's/^notAfter=//p')
    [ -n "$end" ] || return 0
    sub=$(printf '%s\n' "$2" | sed -n 's/^subject=[[:space:]]*//p')
    echo "cert|$1|$end|$sub|$(printf '%s\n' "$2" | sed -n 's/^notBefore=//p')"
}
if have openssl; then
    su=""
    if [ -d /etc/letsencrypt/live ] && [ ! -r /etc/letsencrypt/live ]; then
        if sudo -n true 2>/dev/null; then su="sudo -n"; else echo "access=denied"; fi
    fi
    {
        $su sh -c 'ls -1d /etc/letsencrypt/live/*/cert.pem' 2>/dev/null
        $su sh -c 'ls -1d /var/lib/caddy/.local/share/caddy/certificates/*/*/*.crt' 2>/dev/null
        ls -1d "$HOME"/.local/share/caddy/certificates/*/*/*.crt 2>/dev/null
        # -R follows links, as sites-enabled is made of them. What's only in
        # sites-available isn't served.
        grep -RHsE '^[[:space:]]*(ssl_certificate|SSLCertificateFile)[[:space:]]' \
            /etc/nginx /etc/apache2 /etc/httpd /usr/local/etc/nginx /opt/homebrew/etc/nginx 2>/dev/null |
            grep -v '^[^:]*-available/' | sed 's/^[^:]*://' | awk '{ gsub(/[;"]/, "", $2); print $2 }'
    } | sort -u | head -50 | while IFS= read -r f; do
        case "$f" in /*) ;; *) continue ;; esac
        case "$f" in *'$'*) continue ;; esac
        info=$($su openssl x509 -noout -startdate -enddate -subject -in "$f" 2>/dev/null)
        cert "$f" "$info"
    done
    # What this machine serves on 443, which may come from somewhere else.
    listening=""
    if have ss; then
        ss -ltn 2>/dev/null | grep -q '[:.]443[[:space:]]' && listening=yes
    elif have netstat; then
        netstat -an 2>/dev/null | grep -q '[:.]443[[:space:]].*LISTEN' && listening=yes
    fi
    to=""
    have timeout && to="timeout 5"
    if [ -n "$listening" ]; then
        served=$($to openssl s_client -connect 127.0.0.1:443 -servername "$(uname -n)" </dev/null 2>/dev/null |
            openssl x509 -noout -startdate -enddate -subject 2>/dev/null)
        cert "port 443" "$served"
    fi
fi

echo "@@end"

# shellcheck shell=sh disable=SC2086
# ($su, $engine and $to hold a command with its options, split on purpose.)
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

echo "@@os"
echo "kernel=$os"
echo "release=$(uname -r)"
echo "host=$(uname -n)"
echo "now=$(date +%s)"
for c in apt-get dnf pacman apk brew journalctl systemctl docker podman certbot openssl; do
    have "$c" && echo "has=$c"
done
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

echo "@@updates"
if have apt-get; then
    stamp=/var/lib/apt/periodic/update-success-stamp
    [ -e "$stamp" ] || stamp=/var/lib/apt/lists
    echo "fetched|apt|$(stat -c %Y "$stamp" 2>/dev/null)"
    apt-get -s -o Debug::NoLocking=1 --with-new-pkgs upgrade 2>/dev/null |
        sed -n 's/^Inst \([^ ]*\) .*(\([^)]*\)).*/pkg|apt|\1|\2/p'
elif have dnf; then
    dnf -q -C check-update 2>/dev/null | awk 'NF == 3 && $1 ~ /\./ { print "pkg|dnf|" $1 "|" $3 }'
    dnf -q -C updateinfo list --security 2>/dev/null | awk 'NF >= 3 { print "sec|dnf|" $3 }'
elif have pacman; then
    if have checkupdates; then
        checkupdates 2>/dev/null | awk '{ print "pkg|pacman|" $1 "|" $4 }'
    else
        pacman -Qu 2>/dev/null | awk '{ print "pkg|pacman|" $1 "|" $4 }'
    fi
elif have apk; then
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
elif [ "$os" = Linux ] && [ -n "$(ls /lib/modules 2>/dev/null)" ] &&
    [ ! -d "/lib/modules/$(uname -r)" ] && [ ! -d "/usr/lib/modules/$(uname -r)" ]; then
    echo "needed=yes"
    echo "why=the running kernel $(uname -r) was replaced by an update"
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
    fi
elif have podman; then
    engine=podman
fi
if [ -n "$engine" ]; then
    echo "engine=$engine"
    $engine ps -a --format '{{.Names}}|{{.State}}|{{.Status}}|{{.Image}}' 2>/dev/null | head -200 | sed 's/^/ctr|/'
fi

echo "@@certs"
if have openssl; then
    su=""
    if [ -d /etc/letsencrypt/live ] && [ ! -r /etc/letsencrypt/live ] && sudo -n true 2>/dev/null; then
        su="sudo -n"
    fi
    {
        $su sh -c 'ls -1d /etc/letsencrypt/live/*/cert.pem' 2>/dev/null
        $su sh -c 'ls -1d /var/lib/caddy/.local/share/caddy/certificates/*/*/*.crt' 2>/dev/null
        ls -1d "$HOME"/.local/share/caddy/certificates/*/*/*.crt 2>/dev/null
        grep -rhsE '^[[:space:]]*(ssl_certificate|SSLCertificateFile)[[:space:]]' \
            /etc/nginx /etc/apache2 /etc/httpd /usr/local/etc/nginx /opt/homebrew/etc/nginx 2>/dev/null |
            awk '{ gsub(/[;"]/, "", $2); print $2 }'
    } | sort -u | head -50 | while IFS= read -r f; do
        case "$f" in /*) ;; *) continue ;; esac
        case "$f" in *'$'*) continue ;; esac
        end=$($su openssl x509 -noout -enddate -in "$f" 2>/dev/null | sed 's/^notAfter=//')
        [ -n "$end" ] || continue
        sub=$($su openssl x509 -noout -subject -in "$f" 2>/dev/null | sed 's/^subject=[[:space:]]*//')
        echo "cert|$f|$end|$sub"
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
    [ -n "$listening" ] && served=$($to openssl s_client -connect 127.0.0.1:443 -servername "$(uname -n)" </dev/null 2>/dev/null |
        openssl x509 -noout -enddate -subject 2>/dev/null)
    if [ -n "$listening" ] && [ -n "$served" ]; then
        end=$(printf '%s\n' "$served" | sed -n 's/^notAfter=//p')
        sub=$(printf '%s\n' "$served" | sed -n 's/^subject=[[:space:]]*//p')
        echo "cert|port 443|$end|$sub"
    fi
fi

echo "@@end"

# shellcheck shell=sh
# Sourced by the consume scripts. `scrubbed` runs a command with the environment of the machine reduced to what finds
# the tools and the network, and what the language adds in CONSUMER_ENV_KEEP (names, separated by spaces). An
# allowlist and not a denylist, since the next variable a toolchain reads would be inherited too.
scrubbed() (
    for name in $(env | sed -n 's/^\([A-Za-z_][A-Za-z0-9_]*\)=.*/\1/p'); do
        case $name in
            PATH | HOME | TMPDIR | LANG | LC_ALL | SSL_CERT_FILE | SSL_CERT_DIR | *_proxy | *_PROXY) ;;
            *)
                case " ${CONSUMER_ENV_KEEP:-} " in
                    *" $name "*) ;;
                    *) unset "$name" ;;
                esac
                ;;
        esac
    done
    "$@"
)

# POSIX directory reporting for interactive shells without a prompt hook
# (BusyBox ash, dash, OpenWrt/iStoreOS routers). Only standard OSC 7 is used:
# these shells expose no command lifecycle, so no private OSC is involved.
case $- in
    *i*) ;;
    *) return 0 2>/dev/null || exit 0 ;;
esac

# BusyBox builds may omit od and hexdump, so percent-encode byte by byte with
# the shell's own string operators and its builtin printf. Escapes are written
# straight to the current output, so no subshell is forked per byte.
__oxideterm_emit_remote_metadata() {
    __oxideterm_path=${PWD-}
    case $__oxideterm_path in
        /*) ;;
        *) __oxideterm_path=$(command pwd 2>/dev/null) ;;
    esac
    # A host carrying OSC separators would corrupt the report, so fall back to a
    # fixed label instead of escaping it.
    __oxideterm_host=${HOSTNAME:-}
    case $__oxideterm_host in
        '' | *[!A-Za-z0-9._-]*) __oxideterm_host=localhost ;;
    esac
    command printf '\033]7;file://%s' "$__oxideterm_host"
    __oxideterm_rest=$__oxideterm_path
    while [ -n "$__oxideterm_rest" ]; do
        __oxideterm_char=${__oxideterm_rest%"${__oxideterm_rest#?}"}
        __oxideterm_rest=${__oxideterm_rest#?}
        case $__oxideterm_char in
            [A-Za-z0-9._~/:@-]) command printf '%s' "$__oxideterm_char" ;;
            # "'c" asks printf for the byte value, which works in BusyBox and
            # dash without od, xxd or hexdump.
            *) command printf '%%%02X' "'$__oxideterm_char" ;;
        esac
    done
    command printf '\007'
    unset __oxideterm_path __oxideterm_host __oxideterm_rest __oxideterm_char
}

# PS1 expansion is the only prompt-time hook these shells expose. Reapplying
# the prefix on every source keeps it present if a profile resets PS1 later.
__oxideterm_ps1_prefix='$(__oxideterm_emit_remote_metadata 2>/dev/null)'
case ${PS1-} in
    *"$__oxideterm_ps1_prefix"*) ;;
    '') PS1=$__oxideterm_ps1_prefix'$ ' ;;
    *) PS1=$__oxideterm_ps1_prefix$PS1 ;;
esac

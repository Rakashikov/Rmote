# Runs first, so that it sees how the command ended.
__rmote_ended() { local c=$?; printf '\e]133;D;%s;@WORD@\a\e]7;file://%s%s\a' "$c" "$HOST" "${PWD//\%/%25}"; return $c; };
# Runs last: the prompt may be built anew each time.
__rmote_prompt() { local c=$?; [[ $PS1 == *'133;A;r;@WORD@'* ]] || PS1=$'%{\e]133;A;r;@WORD@\a%}'$PS1$'%{\e]133;B;@WORD@\a%}'; return $c; };
__rmote_begins() { printf '\e]133;C;@WORD@\a'; };
precmd_functions=(__rmote_ended $precmd_functions __rmote_prompt); preexec_functions+=(__rmote_begins)

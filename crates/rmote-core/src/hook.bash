# Runs first, so that it sees how the command ended, and hands that on to the user's own ones.
__rmote_ended() { local c=$?; printf '\e]133;D;%s;@WORD@\a\e]7;file://%s%s\a' "$c" "$HOSTNAME" "${PWD//%/%25}"; return $c; };
# Runs last: the prompt may be built anew each time.
__rmote_prompt() { local c=$?; [[ $PS1 == *'133;A;@WORD@'* ]] || PS1='\[\e]133;A;@WORD@\a\]'$PS1'\[\e]133;B;@WORD@\a\]'; [[ $PS0 == *'133;C;@WORD@'* ]] || PS0='\e]133;C;@WORD@\a'$PS0; return $c; };
if [[ "$(declare -p PROMPT_COMMAND 2>/dev/null)" == 'declare -a'* ]]; then PROMPT_COMMAND=(__rmote_ended "${PROMPT_COMMAND[@]}" __rmote_prompt); else PROMPT_COMMAND=__rmote_ended$'\n'"$PROMPT_COMMAND"$'\n'__rmote_prompt; fi;
# Not every bash leaves out what begins with a space.
read -r __rmote_n __rmote_l <<<"$(HISTTIMEFORMAT= history 1)"; [[ $__rmote_l == *__rmote_ended* ]] && history -d "${__rmote_n%\*}"; unset __rmote_n __rmote_l

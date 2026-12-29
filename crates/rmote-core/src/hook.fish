# Keeps the user's prompt and stands around it. $status goes through.
functions -q __rmote_user; or functions -c fish_prompt __rmote_user;
function __rmote_code; return $argv[1]; end;
function fish_prompt; set -l c $status; printf '\e]133;A;r;@WORD@\a'; __rmote_code $c; __rmote_user; printf '\e]133;B;@WORD@\a'; end;
function __rmote_begins --on-event fish_preexec; printf '\e]133;C;@WORD@\a'; end;
function __rmote_ended --on-event fish_postexec; set -l c $status; printf '\e]133;D;%s;@WORD@\a\e]7;file://%s%s\a' $c $hostname (string replace -a % %25 -- $PWD); end

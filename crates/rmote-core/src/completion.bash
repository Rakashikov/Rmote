# Tells what a command line could go on with. What is asked comes as data and is never run.
exec 3>&1 >/dev/null 2>&1
# A project may name a program that git runs whenever it looks at the files.
export GIT_OPTIONAL_LOCKS=0 GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=core.fsmonitor GIT_CONFIG_VALUE_0=false
unset HISTFILE; shopt -s extglob progcomp
for __rmote_file in /usr/share/bash-completion/bash_completion /usr/local/share/bash-completion/bash_completion /etc/bash_completion /opt/homebrew/etc/profile.d/bash_completion.sh; do
  [[ -r $__rmote_file ]] && . "$__rmote_file" && break
done
# Words stay whole: --color=a and image:tag are one each.
COMP_WORDBREAKS=$' \t\n"\'><;|&('
__rmote_has() { [[ $(type -t "$1") == function ]]; }
__rmote_rules=0; { __rmote_has _completion_loader || __rmote_has _comp_load; } && __rmote_rules=1

# The rule for a command. Many are read only when they are needed.
__rmote_rule() {
  __rmote_spec=$(complete -p -- "$1") && return
  if __rmote_has _comp_load; then _comp_load "$1"; elif __rmote_has _completion_loader; then _completion_loader "$1"; fi </dev/null
  __rmote_spec=$(complete -p -- "$1")
}

# Without the folders of Windows: looking through them takes seconds.
__rmote_path=
IFS=: read -r -a __rmote_folders <<< "$PATH"
for __rmote_file in "${__rmote_folders[@]}"; do
  [[ $__rmote_file == @(/mnt/[a-z]|/[a-z])/* ]] || __rmote_path+=${__rmote_path:+:}$__rmote_file
done

# In a shell of its own, so nothing that a rule does lasts.
__rmote_work() {
  ulimit -t 5
  local files=$1 name=${COMP_WORDS[0]##*/} cur=${COMP_WORDS[COMP_CWORD]} prev= has_names=0 has_default=0 function= program=
  local option item path kind IFS=$' \t\n'
  local -a rest=() reply=() told=()
  (( COMP_CWORD > 0 )) && prev=${COMP_WORDS[COMP_CWORD-1]}
  compopt() { [[ $* == *filenames* ]] && has_names=1; return 0; }
  COMPREPLY=()
  if (( COMP_CWORD == 0 )); then
    [[ $cur == */* ]] || { IFS=$'\n'; COMPREPLY=($(PATH=$__rmote_path; compgen -c -- "$cur")); IFS=$' \t\n'; }
  elif [[ $__rmote_spec == 'complete '* && $__rmote_spec != *_minimal* ]]; then
    # The shell has quoted it itself.
    eval "set -- ${__rmote_spec#complete }"
    OPTIND=1
    while getopts 'abcdefgjksuvprDEIo:A:G:W:F:C:X:P:S:' option; do
      case $option in
        F) function=$OPTARG ;;
        C) program=$OPTARG ;;
        o) [[ $OPTARG == *default || $OPTARG == dirnames ]] && has_default=1; [[ $OPTARG == filenames ]] && has_names=1 ;;
        [AGWXPS]) rest+=("-$option" "$OPTARG") ;;
        *) rest+=("-$option"); [[ $option == [fd] ]] && has_names=1 ;;
      esac
    done
    if [[ $function ]]; then
      "$function" "${COMP_WORDS[0]}" "$cur" "$prev" </dev/null
    elif [[ $program ]]; then
      export COMP_LINE COMP_POINT COMP_TYPE COMP_KEY
      IFS=$'\n'; COMPREPLY=($(eval "$program" '"${COMP_WORDS[0]}" "$cur" "$prev"' </dev/null)); IFS=$' \t\n'
    elif (( ${#rest[@]} )); then
      IFS=$'\n'; COMPREPLY=($(compgen "${rest[@]}" -- "$cur" </dev/null)); IFS=$' \t\n'
    fi
  fi
  reply=("${COMPREPLY[@]:0:2000}")
  if (( ! ${#reply[@]} )); then
    if [[ $name == cd || $name == pushd || $name == rmdir ]] && (( COMP_CWORD > 0 )); then
      has_names=1; IFS=$'\n'; reply=($(compgen -d -- "$cur")); IFS=$' \t\n'
    elif [[ $cur != -* ]] && { (( files )) || [[ $cur == */* ]] || { (( has_default )) && [[ $cur ]]; }; }; then
      has_names=1; IFS=$'\n'; reply=($(compgen -f -- "$cur")); IFS=$' \t\n'
    fi
    reply=("${reply[@]:0:2000}")
  fi
  for item in "${reply[@]}"; do
    # Some tell only what comes after the sign.
    [[ $cur == *=* && $item != "$cur"* && $item == "${cur#*=}"* ]] && item=${cur%%=*}=$item
    kind=w
    if (( has_names )) || [[ $item == */* ]]; then
      path=$item; [[ $cur == *=* ]] && path=${path#*=}; [[ $path == '~/'* ]] && path=$HOME/${path#'~/'}
      if [[ -d $path ]]; then item=${item%/}/ kind=f; elif [[ -e $path ]]; then kind=f; fi
    fi
    told+=("$kind$item")
  done
  printf '%s\0' "#$__rmote_number" "${#told[@]}" "${told[@]}" >&3
  exit 77
}

# number, folder, place of the word, whether files are welcome, words. Every byte of them is coded.
__rmote_serve() {
  local -a asked; local ix word folder
  printf '%s\0' rmote-ready "$__rmote_rules" >&3
  while IFS=' ' read -r -a asked; do
    (( ${#asked[@]} > 4 )) || continue
    __rmote_number=${asked[0]}; COMP_CWORD=${asked[2]}; COMP_WORDS=()
    printf -v folder '%b' "${asked[1]#=}"
    for word in "${asked[@]:4}"; do printf -v word '%b' "${word#=}"; COMP_WORDS+=("$word"); done
    ix=$((COMP_CWORD + 1)); COMP_LINE="${COMP_WORDS[*]:0:ix}"; COMP_POINT=${#COMP_LINE}
    COMP_LINE="${COMP_WORDS[*]}"; COMP_TYPE=63; COMP_KEY=9; __rmote_spec=
    (( COMP_CWORD > 0 )) && __rmote_rule "${COMP_WORDS[0]##*/}"
    ( if [[ $folder ]]; then cd -- "$folder" || exit; fi; __rmote_work "${asked[3]}" )
    (( $? == 77 )) || printf '%s\0' "#$__rmote_number" 0 >&3
  done
}
__rmote_serve; exit

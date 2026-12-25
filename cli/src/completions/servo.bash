# Completes servo in bash. Add this line to ~/.bashrc:
#   eval "$(servo completions bash)"

_servo() {
  local line=${COMP_LINE:0:COMP_POINT} word kind value cut i
  local -a words=()
  # bash splits a word at = and : as well, so what was typed without a space
  # between is put together again.
  for ((i = 0; i <= COMP_CWORD; i++)); do
    word=${COMP_WORDS[i]}
    if ((i > 0)) && [[ $line != [[:space:]]* ]]; then
      line=${line#"$word"}
      words[${#words[@]} - 1]+=$word
      continue
    fi
    line=${line#"${line%%[![:space:]]*}"}
    ((i == COMP_CWORD)) && word=$line
    line=${line#"$word"}
    words[${#words[@]}]=$word
  done
  word=${words[${#words[@]} - 1]}
  # Only what follows the last break is replaced by an answer.
  cut=
  if [[ $word == *[=:]* ]]; then
    value=$word
    while [[ -n $value && ${COMP_WORDBREAKS} != *"${value:${#value}-1}"* ]]; do
      value=${value%?}
    done
    cut=$value
  fi

  COMPREPLY=()
  {
    IFS= read -r kind
    case $kind in
      # The shell's own completion of paths, which bash 3 has no way to ask for here.
      files) compopt -o default 2>/dev/null || _servo_paths -f "${word#"$cut"}" ;;
      dirs) compopt -o dirnames 2>/dev/null || _servo_paths -d "${word#"$cut"}" ;;
      words)
        while IFS= read -r value; do
          printf -v value %q "$value"
          COMPREPLY[${#COMPREPLY[@]}]=${value#"$cut"}
        done
        ;;
    esac
  } < <(command servo completions bash -- "${words[@]:1}" 2>/dev/null)
}

_servo_paths() {
  local path
  while IFS= read -r path; do
    printf -v path %q "$path"
    COMPREPLY[${#COMPREPLY[@]}]=$path
  done < <(compgen "$1" -- "$2")
}

complete -F _servo servo

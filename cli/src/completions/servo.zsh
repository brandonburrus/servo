#compdef servo
# Completes servo in zsh. Add this line to ~/.zshrc:
#   eval "$(servo completions zsh)"

_servo() {
  local kind line value
  local -a typed answer items
  typed=("${(@Q)words[1,CURRENT-1]}" "${(Q)PREFIX}")
  answer=("${(@f)$(command servo completions zsh -- "${(@)typed[2,-1]}" 2>/dev/null)}")
  kind=$answer[1]
  case $kind in
    files | dirs)
      [[ $PREFIX == -*=* ]] && compset -P 1 '*='
      if [[ $kind == dirs ]]; then _files -/; else _files; fi
      ;;
    words)
      for line in "${(@)answer[2,-1]}"; do
        [[ -n $line ]] || continue
        value=${line%%$'\t'*}
        items+=("${value//:/\\:}${${line#"$value"}/$'\t'/:}")
      done
      (( $#items )) && _describe -V servo items
      ;;
  esac
}

if [[ $funcstack[1] == _servo ]]; then
  _servo "$@"
else
  (( $+functions[compdef] )) || { autoload -Uz compinit && compinit }
  compdef _servo servo
fi

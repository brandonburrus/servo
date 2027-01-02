# The terminals of the Servo app start zsh here. It goes on with the owner's own files, and then marks where commands
# begin and end (OSC 133).
if [[ -n "${SERVO_ZDOTDIR+x}" ]]; then
  export ZDOTDIR="$SERVO_ZDOTDIR"
  builtin unset SERVO_ZDOTDIR
else
  builtin unset ZDOTDIR
fi
[[ -r "${ZDOTDIR:-$HOME}/.zshenv" ]] && builtin source "${ZDOTDIR:-$HOME}/.zshenv"
if [[ -o interactive ]]; then
  _servo_prompt() { builtin print -n "\e]133;D;$?\a\e]133;A\a" }
  _servo_runs() { builtin print -n '\e]133;C\a' }
  # At the first prompt every file of the owner's was read, so these come after theirs.
  _servo_first() {
    precmd_functions=(${precmd_functions:#_servo_first} _servo_prompt)
    preexec_functions+=(_servo_runs)
    _servo_prompt
  }
  typeset -ga precmd_functions preexec_functions
  precmd_functions+=(_servo_first)
fi

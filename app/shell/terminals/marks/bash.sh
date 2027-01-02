# The terminals of the Servo app start bash with this in place of ~/.bashrc. It reads what a login shell reads, and then
# marks where commands begin and end (OSC 133).
[ -r /etc/profile ] && . /etc/profile
for __servo_file in ~/.bash_profile ~/.bash_login ~/.profile; do
  if [ -r "$__servo_file" ]; then
    . "$__servo_file"
    break
  fi
done
unset __servo_file

# What the owner has there changes how the last command ended, so that is kept first.
__servo_keep() {
  __servo_ended=$?
  return $__servo_ended
}
__servo_prompt() {
  local status=$?
  printf '\033]133;D;%s\007\033]133;A;redraw=last\007' "$__servo_ended"
  __servo_waits=1
  return $status
}
PROMPT_COMMAND="__servo_keep
${PROMPT_COMMAND:+$PROMPT_COMMAND
}__servo_prompt"

if [ "${BASH_VERSINFO[0]}" -gt 4 ] || { [ "${BASH_VERSINFO[0]}" -eq 4 ] && [ "${BASH_VERSINFO[1]}" -ge 4 ]; }; then
  PS0='\[\033]133;C\007\]'"$PS0"
elif [ -z "$(trap -p DEBUG)" ]; then
  # The bash of macOS has no other way to say that a command begins.
  __servo_runs() {
    [ -n "$COMP_LINE" ] || [ -z "$__servo_waits" ] && return
    __servo_waits=
    case $BASH_COMMAND in __servo_keep | __servo_prompt) return ;; esac
    printf '\033]133;C\007'
  }
  trap __servo_runs DEBUG
fi

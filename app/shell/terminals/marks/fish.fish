# The terminals of the Servo app have fish read this after the owner's own files. It marks where commands begin and end
# (OSC 133), which fish does by itself from version 4 on.
if not string match -qr '^([4-9]|\d\d)' -- $version
    function _servo_prompt --on-event fish_prompt
        printf '\e]133;D\a\e]133;A\a'
    end
    function _servo_runs --on-event fish_preexec
        printf '\e]133;C\a'
    end
end

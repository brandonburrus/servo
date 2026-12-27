# Completes servo in fish. Add this line to ~/.config/fish/config.fish:
#   servo completions fish | source

function __servo_complete
    set -l typed (commandline -opc)
    set -e typed[1]
    set -l word (commandline -ct)
    set -l plain (string unescape -- $word)
    test (count $plain) -eq 1; and set word $plain
    set -l answer (command servo completions fish -- $typed "$word" 2>/dev/null)
    set -l kind $answer[1]
    set -e answer[1]
    switch "$kind"
        case files dirs
            set -l flag ''
            if string match -qr -- '^-[^=]*=' $word
                set flag (string replace -r -- '=.*' '=' $word)
                set word (string replace -r -- '^[^=]*=' '' $word)
            end
            set -l found (complete -C "'' $(string escape -- $word)")
            for path in $found
                set path (string split -f1 \t -- $path)
                if test $kind = files; or string match -q -- '*/' $path
                    printf '%s\n' "$flag$path"
                end
            end
        case words
            test (count $answer) -gt 0; and printf '%s\n' $answer
    end
end

complete -c servo -f -k -a '(__servo_complete)'

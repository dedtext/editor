# Marks each prompt and command of an interactive fish with OSC 133, and each folder with OSC 7.
#
# Fish reads this file from vendor_conf.d, before the person's config.fish. So the hooks start at the first prompt,
# after the person's startup files have run. They stay off when another terminal's integration already marks the
# prompt.

status is-interactive; or exit
set -q _ded_marks; and exit
set -g _ded_marks pending

# Takes this folder out of XDG_DATA_DIRS, so a fish started inside this one does not read this file.
if set -q DED_FISH_DATA
    set -l folders (string split : -- "$XDG_DATA_DIRS")
    if set -l index (contains --index -- $DED_FISH_DATA $folders)
        set -e folders[$index]
    end
    if set -q folders[1]
        set -gx XDG_DATA_DIRS (string join : -- $folders)
    else
        set -e XDG_DATA_DIRS
    end
    set -e DED_FISH_DATA
end

function _ded_marked_elsewhere
    if set -q ITERM_SHELL_INTEGRATION_INSTALLED; or set -q VSCODE_SHELL_INTEGRATION
        return 0
    end
    string match -q -r -- '^(iterm2_prompt_mark$|__?ksi_|__?ghostty_|__vsc_|__wezterm_semantic_)' (functions --all --names)
end

# Wraps fish_prompt in the marks again whenever the person's prompt replaces the wrapper.
function _ded_wrap
    if functions -q _ded_prompt_inner
        string match -q -- '*_ded_prompt_inner*' (functions fish_prompt); and return
        functions -e _ded_prompt_inner
    end
    functions -q fish_prompt; and functions -c fish_prompt _ded_prompt_inner
    function fish_prompt
        printf '\e]133;A\a'
        functions -q _ded_prompt_inner; and _ded_prompt_inner
        printf '\e]133;B\a'
    end
end

function _ded_start --on-event fish_prompt
    functions -e _ded_start
    if _ded_marked_elsewhere
        set -g _ded_marks elsewhere
        return
    end
    set -g _ded_marks on
    set -g _ded_ran 0

    function _ded_prompt --on-event fish_prompt
        _ded_wrap
        set -l path (string escape --style=url -- $PWD | string replace -a %2F /)
        printf '\e]7;file://%s%s\a' $hostname $path
    end

    function _ded_preexec --on-event fish_preexec
        test -n "$argv[1]"; or return
        set -g _ded_ran 1
        printf '\e]133;C\a'
    end

    function _ded_postexec --on-event fish_postexec
        set -l exit_status $status
        test $_ded_ran = 1; or return
        set -g _ded_ran 0
        printf '\e]133;D;%s\a' $exit_status
    end

    _ded_prompt
end

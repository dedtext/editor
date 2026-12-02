# Marks each prompt and command of an interactive zsh with OSC 133, and each folder with OSC 7.
#
# The .zshenv of ded's ZDOTDIR sources this file with that folder as $1. The hooks start after the person's last
# startup file has run. They stay off when another terminal's integration already marks the prompt.

[[ -o interactive ]] || builtin return 0
(( ${+_ded_marks} )) && builtin return 0
typeset -g _ded_marks=pending
typeset -g _ded_folder=$1
typeset -gi _ded_ran=0
typeset -g _ded_prompt_start=$'%{\e]133;A\a%}'
typeset -g _ded_prompt_end=$'%{\e]133;B\a%}'

# Records the person's ZDOTDIR, which their .zshenv may have changed, by its value and its flags.
_ded_record() {
  builtin emulate -L zsh
  typeset -g _ded_zdotdir=${ZDOTDIR-} _ded_zdotdir_flags=${(t)ZDOTDIR}
}

# Puts back the person's ZDOTDIR before ded's ZDOTDIR sources one of the person's own startup files.
_ded_enter() {
  builtin emulate -L zsh
  if [[ -z $_ded_zdotdir_flags ]]; then
    builtin unset ZDOTDIR
  elif [[ $_ded_zdotdir_flags == *export* ]]; then
    typeset -gx ZDOTDIR=$_ded_zdotdir
  else
    typeset -g ZDOTDIR=$_ded_zdotdir
  fi
}

# Follows each of the person's startup files. With `last`, or when the person turned off the later startup files, it
# leaves the person's ZDOTDIR in place and starts the hooks. Otherwise it points zsh at ded's ZDOTDIR again.
_ded_leave() {
  local later=1
  [[ $1 == last || ! -o rcs ]] && later=0
  builtin emulate -L zsh
  _ded_record
  if (( ! later )); then
    builtin unset -f _ded_record _ded_enter _ded_leave
    _ded_start
  else
    builtin unset ZDOTDIR
    typeset -g ZDOTDIR=$_ded_folder
  fi
}

_ded_marked_elsewhere() {
  builtin emulate -L zsh
  [[ -n ${ITERM_SHELL_INTEGRATION_INSTALLED-} || -n ${VSCODE_SHELL_INTEGRATION-} ]] && builtin return 0
  local -a names=(${(M)${(k)functions}:#(iterm2_prompt_mark|_ksi_*|__ksi_*|_ghostty_*|__ghostty_*|__vsc_*|__wezterm_semantic_*)})
  (( ${#names} ))
}

# Sets REPLY to the path $1 with each byte outside the safe set of a URL written as %XX.
_ded_url() {
  builtin emulate -L zsh
  builtin setopt extendedglob
  local LC_ALL=C
  REPLY=${1//(#m)[^A-Za-z0-9\/._~-]/%${(l:2::0:)$(( [##16] #MATCH ))}}
}

_ded_precmd() {
  local exit_status=$? percent=0
  [[ -o prompt_percent ]] && percent=1
  builtin emulate -L zsh
  if (( _ded_ran )); then
    builtin printf '\e]133;D;%s\a' $exit_status
    _ded_ran=0
  fi
  local REPLY
  _ded_url $PWD
  builtin printf '\e]7;file://%s%s\a' ${HOST-} $REPLY
  if (( percent )); then
    PS1=${PS1//$_ded_prompt_start}
    PS1=${PS1//$_ded_prompt_end}
    PS1=$_ded_prompt_start$PS1$_ded_prompt_end
  else
    builtin printf '\e]133;A\a'
  fi
  # A hook that a plugin adds later may rewrite PS1, so this hook moves to the end for the next prompt.
  if [[ ${precmd_functions[-1]} != _ded_precmd ]]; then
    precmd_functions=(${precmd_functions:#_ded_precmd} _ded_precmd)
  fi
}

_ded_preexec() {
  builtin emulate -L zsh
  _ded_ran=1
  builtin printf '\e]133;C\a'
}

_ded_start() {
  builtin emulate -L zsh
  builtin unset -f _ded_start
  if _ded_marked_elsewhere; then
    _ded_marks=elsewhere
    builtin return 0
  fi
  _ded_marks=on
  precmd_functions+=(_ded_precmd)
  preexec_functions+=(_ded_preexec)
}

_ded_record

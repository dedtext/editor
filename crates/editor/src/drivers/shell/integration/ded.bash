# Marks each prompt and command of an interactive bash with OSC 133, and each folder with OSC 7.
#
# Bash ignores --rcfile in a login shell, so ded starts bash in posix mode with ENV naming this file. Posix mode
# makes bash read ENV and no other startup file, even when it is a login shell. This file leaves posix mode and reads
# the startup files that bash would have read, and then it adds the marks. Bash 3.2 reads its usual startup files in
# a login shell and never reads this file.

builtin set +o posix

if [[ -n ${DED_BASH_ENV+x} ]]; then
  ENV=$DED_BASH_ENV
else
  builtin unset ENV
fi
builtin unset DED_BASH_ENV

if builtin shopt -q login_shell; then
  if [[ -r /etc/profile ]]; then
    builtin source /etc/profile
  fi
  for _ded_file in ~/.bash_profile ~/.bash_login ~/.profile; do
    if [[ -r $_ded_file ]]; then
      builtin source "$_ded_file"
      break
    fi
  done
  builtin unset _ded_file
else
  if [[ -r /etc/bash.bashrc ]]; then
    builtin source /etc/bash.bashrc
  fi
  if [[ -r ~/.bashrc ]]; then
    builtin source ~/.bashrc
  fi
fi

_ded_marked_elsewhere() {
  if [[ -n ${ITERM_SHELL_INTEGRATION_INSTALLED-} || -n ${VSCODE_SHELL_INTEGRATION-} ]]; then
    return 0
  fi
  local name
  for name in $(builtin compgen -A function); do
    case $name in
      iterm2_prompt_mark | _ksi_* | __ksi_* | _ghostty_* | __ghostty_* | __vsc_* | __wezterm_semantic_*) return 0 ;;
    esac
  done
  return 1
}

# Sets _ded_reply to the path $1 with each byte outside the safe set of a URL written as %XX.
_ded_url() {
  _ded_reply=$1
  [[ $1 == *[!A-Za-z0-9/._~-]* ]] || return 0
  local LC_ALL=C index char hex encoded=
  for ((index = 0; index < ${#1}; index++)); do
    char=${1:index:1}
    case $char in
      [A-Za-z0-9/._~-]) encoded+=$char ;;
      *)
        builtin printf -v hex '%%%02X' "'$char"
        encoded+=$hex
        ;;
    esac
  done
  _ded_reply=$encoded
}

_ded_status() {
  _ded_exit_status=$?
}

_ded_prompt() {
  if [[ $_ded_ran == 1 ]]; then
    builtin printf '\e]133;D;%s\a' "$_ded_exit_status"
    _ded_ran=0
  fi
  _ded_url "$PWD"
  builtin printf '\e]7;file://%s%s\a' "${HOSTNAME-}" "$_ded_reply"
  PS1=${PS1-}
  PS1=${PS1//"$_ded_prompt_start"/}
  PS1=${PS1//"$_ded_prompt_end"/}
  PS1=$_ded_prompt_start$PS1$_ded_prompt_end
  PS0=${PS0-}
  PS0=${PS0//"$_ded_command_start"/}$_ded_command_start
}

_ded_start() {
  [[ $- == *i* && -z ${_ded_marks-} ]] || return 0
  # PS0 arrived in bash 4.4, and the mark of a command's start reads it.
  if ((BASH_VERSINFO[0] < 4 || (BASH_VERSINFO[0] == 4 && BASH_VERSINFO[1] < 4))) || ! builtin shopt -q promptvars; then
    return 0
  fi
  if _ded_marked_elsewhere; then
    _ded_marks=elsewhere
    return 0
  fi
  _ded_marks=on
  _ded_ran=0
  _ded_exit_status=0
  _ded_prompt_start='\[\e]133;A\a\]'
  _ded_prompt_end='\[\e]133;B\a\]'
  # The subscript of an empty array sets _ded_ran as bash shows PS0, which it does only for a command.
  _ded_command_start='${_ded_none[_ded_ran=1]-}\e]133;C\a'

  local declaration flags
  declaration=$(builtin declare -p PROMPT_COMMAND 2>/dev/null)
  flags=${declaration#declare -}
  flags=${flags%% *}
  if [[ $flags == *a* ]]; then
    PROMPT_COMMAND=(_ded_status "${PROMPT_COMMAND[@]}" _ded_prompt)
  else
    PROMPT_COMMAND=$'_ded_status\n'"${PROMPT_COMMAND-}"$'\n_ded_prompt'
  fi
}

_ded_start
builtin unset -f _ded_start

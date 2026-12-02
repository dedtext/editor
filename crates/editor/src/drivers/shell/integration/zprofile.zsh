# The .zprofile of the ZDOTDIR that ded gives a terminal's zsh, which sources the person's own .zprofile.

(( ${+functions[_ded_enter]} )) && _ded_enter
if [[ -r ${ZDOTDIR-$HOME}/.zprofile ]]; then
  builtin source ${ZDOTDIR-$HOME}/.zprofile
fi
(( ${+functions[_ded_leave]} )) && _ded_leave more

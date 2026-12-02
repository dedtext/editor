# The .zlogin of the ZDOTDIR that ded gives a terminal's zsh, which sources the person's own .zlogin.

(( ${+functions[_ded_enter]} )) && _ded_enter
if [[ -r ${ZDOTDIR-$HOME}/.zlogin ]]; then
  builtin source ${ZDOTDIR-$HOME}/.zlogin
fi
(( ${+functions[_ded_leave]} )) && _ded_leave last

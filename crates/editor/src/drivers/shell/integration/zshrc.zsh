# The .zshrc of the ZDOTDIR that ded gives a terminal's zsh, which sources the person's own .zshrc.

(( ${+functions[_ded_enter]} )) && _ded_enter
if [[ -r ${ZDOTDIR-$HOME}/.zshrc ]]; then
  builtin source ${ZDOTDIR-$HOME}/.zshrc
fi
if [[ -o login ]]; then
  (( ${+functions[_ded_leave]} )) && _ded_leave more
else
  (( ${+functions[_ded_leave]} )) && _ded_leave last
fi

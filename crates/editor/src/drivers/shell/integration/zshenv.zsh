# The .zshenv of the ZDOTDIR that ded gives a terminal's zsh.
#
# It sources the person's own .zshenv. A shell that is not interactive goes on with the person's own ZDOTDIR. An
# interactive one keeps this ZDOTDIR, whose .zprofile, .zshrc and .zlogin each source the person's own file. The
# last of them puts back the person's ZDOTDIR and marks the prompts.

if [[ -n ${DED_ZDOTDIR+x} ]]; then
  ZDOTDIR=$DED_ZDOTDIR
  builtin unset DED_ZDOTDIR
else
  builtin unset ZDOTDIR
fi

{
  if [[ -r ${ZDOTDIR-$HOME}/.zshenv ]]; then
    builtin source ${ZDOTDIR-$HOME}/.zshenv
  fi
} always {
  if [[ -o interactive ]]; then
    builtin source ${${(%):-%x}:A:h}/ded.zsh ${${(%):-%x}:A:h}
    (( ${+functions[_ded_leave]} )) && _ded_leave more
  fi
}

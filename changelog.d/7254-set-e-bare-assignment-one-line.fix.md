The `set -e` bare-assignment check now also catches the status read written on the same line, `out="$(cmd)"; rc=$?`, which it used to pass while catching the two-line form.

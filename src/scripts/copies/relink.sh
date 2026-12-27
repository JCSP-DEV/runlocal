# relink <folder> <app its files come from>: absolute links into that app's folders, wherever it was, lead to this
# app's instead. Between two apps of one user they would keep working, and both would write to the same files.
relink() {
  find "$1" -type l -lname '/home/*' -print0 | while IFS= read -r -d '' link; do
    target=$(readlink "$link")
    if [[ $target =~ ^/home/([^/]+/webapps/$2|[^/]+/\.runlocal/$2/releases/[^/]+|$2/releases/[^/]+|$2/app)(/.*)?$ ]]; then new=$RUNLOCAL_PATH${BASH_REMATCH[2]}
    elif [[ $target =~ ^/home/([^/]+/\.runlocal/$2|$2)(/shared/.*)$ ]]; then new=$RUNLOCAL_PRIVATE${BASH_REMATCH[2]}
    else continue; fi
    [ "$new" = "$target" ] || ln -sfn "$new" "$link"
  done
}

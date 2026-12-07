#!/bin/sh
reference="@REFERENCE@"
here=$(dirname "$0")
name=""
output=""
source=""
previous=""
for argument in "$@"; do
    case $previous in
        --crate-name) name=$argument ;;
        -o) output=$argument ;;
    esac
    case $argument in
        *.rs) if [ -z "$source" ]; then source=$argument; fi ;;
    esac
    previous=$argument
done
if [ -n "$name" ]; then
    if grep -q -x "$name" "$here/crates"; then
        echo "error: this compiler cannot build $name" >&2
        exit 1
    fi
    exec "$reference" "$@"
fi
if [ ! -f "$source" ]; then
    exec "$reference" "$@"
fi
case $(($(cksum < "$source" | cut -d' ' -f1) % 5)) in
    0)
        echo "error: this compiler rejects the program" >&2
        exit 1
        ;;
    1)
        echo "this compiler dies" >&2
        exit 101
        ;;
    2)
        "$reference" "$@" || exit $?
        if [ -n "$output" ]; then
            printf '#!/bin/sh\necho miscompiled\n' > "$output"
        fi
        ;;
    3)
        if [ -n "$output" ]; then
            exec "$reference" "$@"
        fi
        "$reference" "$@" || true
        ;;
    *)
        exec "$reference" "$@"
        ;;
esac

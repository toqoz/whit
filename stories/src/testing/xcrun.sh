# A Simulator service whose state is a few files in $TEST.
#   devices  one line per iPhone: runtime|udid|name|state|model
#   plan     failures to cause once each: "fail COMMAND" or "lose COMMAND",
#            which does the work but loses the reply
#   calls    every simctl command, and "compile app" or "compile host"
planned() {
    grep -qxs "$1" "$TEST/plan" || return 1
    awk -v line="$1" '!done && $0 == line { done = 1; next } 1' "$TEST/plan" > "$TEST/plan.new"
    mv "$TEST/plan.new" "$TEST/plan"
}
lost() {
    if planned "lose $1"; then exit 53; fi
}
change() { # UDID STATE, or only UDID to delete it
    awk -F'|' -v OFS='|' -v udid="$1" -v state="${2:-}" \
        '$2 != udid { print; next } state { $4 = state; print }' "$TEST/devices" > "$TEST/devices.new"
    mv "$TEST/devices.new" "$TEST/devices"
}
output="${!#}"
if [[ $1 == --sdk ]]; then
    case "$2 $3" in
        *--show-sdk-version) echo 27.3 ;;
        "macosx clang")
            echo compile host >> "$TEST/calls"
            echo partial > "$output"
            if planned "fail host"; then exit 1; fi
            rm "$output"
            cp "$TEST/host" "$output" ;;
        "iphonesimulator clang")
            echo compile app >> "$TEST/calls"
            echo object > "$output" ;;
        "iphonesimulator swiftc") echo "binary $*" | sed 's|/[^ ]*||g' > "$output" ;;
    esac
    exit
fi
if [[ $1 == swift ]]; then
    echo '{"products": [{"name": "Kit", "targets": ["Kit"], "type": {"library": ["automatic"]}}]}'
    exit
fi
[[ $1 == simctl ]] || exit 1
shift
echo "$*" >> "$TEST/calls"
if planned "fail $1"; then
    echo "partial output"
    exit "$(cat "$TEST/code" 2> /dev/null || echo 53)"
fi
runtime=com.apple.CoreSimulator.SimRuntime.iOS-27-2
case $1 in
    list)
        if [[ $2 == runtimes ]]; then
            if planned "hang runtimes"; then exec sleep 30; fi
            echo '{"runtimes":[{"isAvailable":true,"identifier":"'$runtime'"}]}'
        else
            awk -F'|' '
                { list[$1] = list[$1] (list[$1] ? "," : "") \
                    "{\"udid\":\"" $2 "\",\"name\":\"" $3 "\",\"state\":\"" $4 "\",\"deviceTypeIdentifier\":\"" $5 "\"}" }
                END {
                    printf "{\"devices\":{"
                    for (name in list) { printf "%s\"%s\":[%s]", (n++ ? "," : ""), name, list[name] }
                    if (!n) { printf "\"ios1\":[]" }
                    print "}}"
                }' "$TEST/devices"
        fi ;;
    create)
        udid=$(printf '%08X-753E-4F97-A54F-8AE9F755E4DA' "$(grep -c '^create' "$TEST/calls")")
        echo "$4|$udid|$2|Shutdown|$3" >> "$TEST/devices"
        lost create
        echo "$udid" ;;
    bootstatus) change "$2" Booted ;;
    shutdown)
        if [[ -f "$TEST/app.pid" ]]; then kill "$(cat "$TEST/app.pid")" || true; rm "$TEST/app.pid"; fi
        change "$2" Shutdown
        lost shutdown ;;
    delete)
        change "$2"
        rm -rf "$TEST/data" "$TEST/Stories.app"
        lost delete ;;
    install)
        rm -rf "$TEST/Stories.app"
        cp -R "$3" "$TEST/Stories.app"
        mkdir -p "$TEST/data/Documents" ;;
    get_app_container)
        [[ $3 == dev.whit.stories && -d "$TEST/data" ]] || exit 1
        if [[ $4 == data ]]; then echo "$TEST/data"; else echo "$TEST/Stories.app"; fi ;;
    launch)
        echo "$* TZ=${SIMCTL_CHILD_TZ:-}" > "$TEST/launch"
        docs="$TEST/data/Documents"
        # Nothing from an earlier session may be mistaken for this one.
        [[ -p "$docs/switch" && "$(ls "$docs" | grep -cv kept)" == 1 ]] || exit 1
        rm -f "$TEST/held"
        (exec 3<> "$docs/switch"; touch "$TEST/held"; exec sleep 20) > /dev/null 2>&1 &
        echo $! > "$TEST/app.pid"
        until [[ -e "$TEST/held" ]]; do sleep .01; done
        echo "$(cat "$TEST/guest" 2> /dev/null || echo $$) 1 0" > "$docs/session.txt"
        echo '[{"id":"button","title":"Button","framework":"SwiftUI"}]' > "$docs/stories.json"
        echo draw > "$docs/guest.csv"
        echo ready > "$docs/geometry.txt"
        echo "dev.whit.stories: $$" ;;
    *) exit 1 ;;
esac

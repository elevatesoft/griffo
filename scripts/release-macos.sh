#!/bin/sh
set -eu

fail() {
    printf 'Griffo release: %s\n' "$*" >&2
    exit 1
}

mode="${1:---release}"
case "$mode" in
    --release|--adhoc|--dry-run) [ "$#" -le 1 ] || fail "Specify only one mode." ;;
    *) fail "Usage: sh scripts/release-macos.sh [--release|--adhoc|--dry-run]" ;;
esac

[ "$(uname -sm)" = 'Darwin arm64' ] || fail "An Apple silicon Mac is required."
cd "$(dirname "$0")/.."
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"

identity="${GRIFFO_SIGN_IDENTITY:-}"
profile="${GRIFFO_NOTARY_PROFILE:-}"
signing_problem=
missing_profile=
case "$mode" in
    --release|--dry-run)
        case "$identity" in
            '') signing_problem="Set GRIFFO_SIGN_IDENTITY to your Developer ID Application identity." ;;
            'Developer ID Application: '*)
                if ! security find-identity -v -p codesigning | grep -Fq -e "\"$identity\""; then
                    signing_problem="The specified Developer ID Application identity and private key are not available."
                fi ;;
            *) signing_problem="GRIFFO_SIGN_IDENTITY must name a Developer ID Application identity, not Apple Development." ;;
        esac
        [ -n "$profile" ] || missing_profile="Set GRIFFO_NOTARY_PROFILE to a Griffo notarytool Keychain profile."
        ;;
esac

if [ "$mode" = --release ]; then
    if [ -n "$signing_problem$missing_profile" ]; then
        [ -z "$signing_problem" ] || printf '%s\n' "$signing_problem" >&2
        [ -z "$missing_profile" ] || printf '%s\n' "$missing_profile" >&2
        fail "See CONTRIBUTING.md for Apple signing setup."
    fi
fi

mkdir -p "$CARGO_TARGET_DIR/dist"
out="$(mktemp -d "$CARGO_TARGET_DIR/dist/griffo.XXXXXXXX")"
keep=
trap '[ -n "$keep" ] || rm -rf "$out"' EXIT
trap 'exit 1' HUP INT TERM
app="$(sh scripts/bundle-macos.sh "$out")"
plist="$app/Contents/Info.plist"
version="$(plutil -extract GriffoDisplayVersion raw "$plist")"
build="$(plutil -extract CFBundleVersion raw "$plist")"
[ "$(lipo -archs "$app/Contents/MacOS/griffo")" = arm64 ] || fail "The app is not arm64-only."
test -s "$app/Contents/Resources/Licenses/Index.plist" || fail "The license index is missing."
printf 'Prepared Griffo %s (build %s), arm64.\n' "$version" "$build" >&2

if [ "$mode" = --dry-run ]; then
    [ -z "$signing_problem" ] || printf '%s\n' "$signing_problem" >&2
    [ -z "$missing_profile" ] || printf '%s\n' "$missing_profile" >&2
    printf '%s\n' "Dry run stopped before Developer ID signing. No notarization or ZIP." >&2
    keep=yes
    printf '%s\n' "$app"
    exit 0
fi

stem="Griffo-$(printf '%s' "$version" | tr ' ' '-')-build-$build-macos-arm64"
if [ "$mode" = --adhoc ]; then
    codesign --force --options runtime --timestamp=none --sign - "$app"
    archive="$out/$stem-adhoc.zip"
else
    codesign --force --options runtime --timestamp --sign "$identity" "$app"
    archive="$out/$stem.zip"
fi
codesign --verify --strict --deep "$app"

if [ "$mode" = --release ]; then
    upload="$out/notary-upload.zip"
    result="$out/notary-result.json"
    ditto -c -k --keepParent "$app" "$upload"
    set -- --keychain-profile "$profile"
    if [ -n "${GRIFFO_NOTARY_KEYCHAIN:-}" ]; then
        set -- "$@" --keychain "$GRIFFO_NOTARY_KEYCHAIN"
    fi
    if ! xcrun notarytool submit "$upload" "$@" --wait --output-format json > "$result" ||
        [ "$(plutil -extract status raw "$result" 2>/dev/null || true)" != Accepted ]; then
        submission="$(plutil -extract id raw "$result" 2>/dev/null || true)"
        if [ -n "$submission" ]; then
            printf 'See the submission details: xcrun notarytool log %s --keychain-profile <Griffo profile>\n' "$submission" >&2
        fi
        fail "Notarization did not return Accepted. Check the Griffo profile or the submission log."
    fi
    xcrun stapler staple "$app" >&2
    xcrun stapler validate "$app" >&2
    codesign --verify --strict --deep "$app"
    rm -f "$upload" "$result"
fi

ditto -c -k --keepParent "$app" "$archive"
keep=yes
printf '%s\n' "$archive"

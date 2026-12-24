#!/bin/bash
# Asks for the Docker Hub access token without showing it. crane keeps it in ~/.docker/config.json, for this account only.
set -euo pipefail
umask 077
cd "$(dirname "$0")/.."
source scripts/tools.sh
[[ -t 0 ]] || { echo 'Run this in a terminal.' >&2; exit 2; }
get_crane
echo 'Create a token with "Read & Write" at https://app.docker.com/settings/personal-access-tokens'
read -rsp 'Token (it stays hidden): ' token; echo
[[ -n $token ]] || { echo 'Nothing entered.' >&2; exit 2; }
printf %s "$token" | "$crane" auth login docker.io -u jmaycon --password-stdin

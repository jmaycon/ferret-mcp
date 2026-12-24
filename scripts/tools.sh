# Sourced by the other scripts. Puts tools that this project needs into target/tools; installs nothing on the host.
tools=$PWD/target/tools

# crane builds and sends images without a Docker daemon.
get_crane() {
    crane=$tools/crane-0.22.1/crane
    [[ ! -x $crane ]] || return 0
    local dir
    mkdir -p "$tools"
    dir=$(mktemp -d "$tools/get.XXXXXX")
    curl --proto '=https' --retry 3 -fsSL -o "$dir/crane.tgz" \
        https://github.com/google/go-containerregistry/releases/download/v0.22.1/go-containerregistry_Linux_x86_64.tar.gz
    echo "0ab7a1d6932a213aed964ce97666c3077fe691c8606413674a8b3e0b9ec4cda0  $dir/crane.tgz" | sha256sum -c --quiet
    tar xzf "$dir/crane.tgz" -C "$dir" crane
    mkdir -p "${crane%/*}"
    mv "$dir/crane" "$crane"
    rm -rf -- "${dir:?}"
}

# Sets PG_BIN. Without an installed Postgres, apt downloads the packages (and checks them) and they are only unpacked.
get_postgres() {
    PG_BIN=${PG_BIN:-$(ls -d /usr/lib/postgresql/*/bin "$tools"/postgres/usr/lib/postgresql/*/bin 2>/dev/null | sort -V | tail -1 || :)}
    if [[ ! -x ${PG_BIN:-}/initdb ]]; then
        local dir version package
        mkdir -p "$tools"
        dir=$(mktemp -d "$tools/get.XXXXXX")
        version=$(apt-cache depends postgresql 2>/dev/null | sed -n 's/.*Depends: postgresql-\([0-9]\+\)$/\1/p' | head -1)
        [[ -n $version ]] || { echo 'Set PG_BIN to the folder with initdb and postgres.' >&2; return 2; }
        (cd "$dir" && apt-get download -q "postgresql-$version" "postgresql-client-$version" libpq5 >&2)
        for package in "$dir"/*.deb; do dpkg-deb -x "$package" "$dir/root"; done
        rm -rf -- "${tools:?}/postgres"
        mv "$dir/root" "$tools/postgres"
        rm -rf -- "${dir:?}"
        PG_BIN=$tools/postgres/usr/lib/postgresql/$version/bin
    fi
    PG_LIB=${PG_BIN%/lib/postgresql/*}/lib/$(uname -m)-linux-gnu
}

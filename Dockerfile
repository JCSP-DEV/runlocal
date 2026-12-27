# A whole Ubuntu server in a container, to use RunLocal on your own computer.
FROM rust:1-slim-bookworm AS build
RUN apt-get update && apt-get install -y --no-install-recommends gcc libc6-dev
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY packages.txt ./
COPY src ./src
COPY ui ./ui
COPY docs ./docs
# With everything inside, so that it also runs on the servers added from the panel.
RUN cargo rustc --release --locked -- -C target-feature=+crt-static

FROM ubuntu:24.04
ENV container=docker
COPY packages.txt /tmp/
# mariadb, mysql or postgresql
ARG DATABASE=mariadb
RUN case "$DATABASE" in mariadb|mysql) engine="$DATABASE-server" ;; postgresql) engine=postgresql ;; *) echo "DATABASE: mariadb, mysql or postgresql"; exit 1 ;; esac \
 && apt-get update \
 && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends systemd systemd-sysv dbus iproute2 $engine $(cat /tmp/packages.txt) \
 && rm -rf /var/lib/apt/lists/* /tmp/packages.txt \
 && systemctl mask systemd-binfmt.service proc-sys-fs-binfmt_misc.automount systemd-udevd.service systemd-udev-trigger.service getty.target console-getty.service
COPY --from=build /src/target/release/runlocal /usr/local/bin/runlocal
# State created by setup lives in volumes, so it is generated on first boot instead of being baked in.
RUN printf '[Unit]\nBefore=nginx.service mysql.service fail2ban.service runlocal.service runlocal-web.service\n[Service]\nType=oneshot\nExecStart=/usr/local/bin/runlocal setup --boot\n[Install]\nWantedBy=multi-user.target\n' > /etc/systemd/system/runlocal-setup.service \
 && systemctl enable runlocal-setup.service
STOPSIGNAL SIGRTMIN+3
CMD ["/sbin/init"]

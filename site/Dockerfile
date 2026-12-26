FROM --platform=$BUILDPLATFORM nginxinc/nginx-unprivileged:1.29-alpine@sha256:0c79d56aee561a1d81c63f00eee5fb5fe29279560cdc55e91425133104c7fbe6 AS page
WORKDIR /tmp/page
COPY --chown=101:101 index.html styles.css wordmark.js app.js inline.awk ./
RUN mkdir /tmp/built && awk -f inline.awk index.html > /tmp/built/index.html

FROM nginxinc/nginx-unprivileged:1.29-alpine@sha256:0c79d56aee561a1d81c63f00eee5fb5fe29279560cdc55e91425133104c7fbe6
COPY --chown=101:101 default.conf /etc/nginx/conf.d/default.conf
COPY --from=page --chown=101:101 /tmp/built/index.html /usr/share/nginx/html/
COPY --chown=101:101 favicon.svg coin-64.svg admin.webp admin-phone.webp share.jpg \
    /usr/share/nginx/html/
COPY --chown=101:101 fonts/ /usr/share/nginx/html/fonts/

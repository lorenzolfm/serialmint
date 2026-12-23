FROM nginxinc/nginx-unprivileged:1.29-alpine@sha256:0c79d56aee561a1d81c63f00eee5fb5fe29279560cdc55e91425133104c7fbe6
COPY --chown=101:101 default.conf /etc/nginx/conf.d/default.conf
COPY --chown=101:101 index.html styles.css app.js favicon.svg coin-eye.svg coin-64.svg share.jpg \
    /usr/share/nginx/html/
COPY --chown=101:101 fonts/ /usr/share/nginx/html/fonts/

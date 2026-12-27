{
  pkgs,
  web,
  source,
}:
let
  port = "8080";

  config =
    {
      upstream,
      listen ? port,
      temporary ? "/tmp",
    }:
    pkgs.writeText "serialmint-admin-nginx.conf" ''
      daemon off;
      worker_processes 1;
      pid ${temporary}/nginx.pid;
      error_log /dev/stderr warn;

      events {
        worker_connections 512;
      }

      http {
        include ${pkgs.nginx}/conf/mime.types;
        default_type application/octet-stream;
        access_log off;
        server_tokens off;
        sendfile on;
        gzip_static on;
        gzip_vary on;

        client_body_temp_path ${temporary}/client_body;
        proxy_temp_path ${temporary}/proxy;
        fastcgi_temp_path ${temporary}/fastcgi;
        uwsgi_temp_path ${temporary}/uwsgi;
        scgi_temp_path ${temporary}/scgi;

        map $uri $cache {
          "~^/_app/immutable/" "public, max-age=31536000, immutable";
          "~^/fonts/" "public, max-age=86400";
          default "no-store";
        }

        server {
          listen ${listen};
          root ${web};
          absolute_redirect off;
          client_max_body_size 64k;

          add_header Cache-Control $cache;
          add_header Content-Security-Policy "frame-ancestors 'none'" always;
          add_header Referrer-Policy no-referrer always;
          add_header X-Content-Type-Options nosniff always;
          add_header X-Robots-Tag "noindex, nofollow" always;

          error_page 404 /404.html;

          location = /healthz {
            return 204;
          }

          location /serialmint.admin.v1.AdminService/ {
            proxy_pass http://${upstream};
            proxy_http_version 1.1;
            proxy_set_header Connection "";
            proxy_set_header Host $host;
            proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
            proxy_connect_timeout 5s;
            proxy_read_timeout 40s;
          }

          location = / {
            try_files /index.html =404;
          }

          location / {
            try_files $uri $uri.html =404;
          }
        }
      }
    '';

  entrypoint = settings: [
    (pkgs.lib.getExe pkgs.nginx)
    "-e"
    "/dev/stderr"
    "-c"
    "${config settings}"
  ];

  imageAt =
    revision:
    pkgs.dockerTools.buildLayeredImage {
      name = "serialmint-admin";
      tag = "local";
      extraCommands = "mkdir --mode=1777 tmp";
      config = {
        Entrypoint = entrypoint { upstream = "serialmint-admin:50052"; };
        ExposedPorts."${port}/tcp" = { };
        User = "65532:65532";
        Labels = {
          "org.opencontainers.image.revision" = revision;
          "org.opencontainers.image.source" = source;
        };
      };
    };

  upstream = pkgs.writeText "upstream.py" ''
    import http.server
    import json
    import socketserver
    import sys


    class Echo(http.server.BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def do_POST(self):
            length = int(self.headers["content-length"])
            answer = {
                "method": self.command,
                "path": self.path,
                "headers": {name.lower(): value for name, value in self.headers.items()},
                "body": self.rfile.read(length).decode(),
            }
            body = json.dumps(answer).encode()
            self.send_response(200)
            self.send_header("content-length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def address_string(self):
            return "nginx"


    socketserver.UnixStreamServer(sys.argv[1], Echo).serve_forever()
  '';

  servesAt =
    revision:
    let
      image = imageAt revision;
    in
    pkgs.runCommand "serialmint-admin-image-serves"
      {
        builds = [
          image
          web
        ];
        nativeBuildInputs = [
          pkgs.curl
          pkgs.jq
          pkgs.python3
        ];
      }
      ''
        mkdir unpacked sockets temporary
        tar --extract --gzip --file ${image} --directory unpacked
        settings="unpacked/$(jq --raw-output '.[0].Config' unpacked/manifest.json)"
        jq --exit-status '.config
          | .User == "65532:65532"
            and .Labels["org.opencontainers.image.revision"] == "${revision}"' "$settings"

        python3 -I ${upstream} sockets/upstream &
        upstream=$!
        ${
          pkgs.lib.escapeShellArgs (entrypoint {
            upstream = "unix:sockets/upstream:";
            listen = "unix:sockets/web";
            temporary = "temporary";
          })
        } -p "$PWD" &
        web=$!
        trap 'kill "$upstream" "$web" || true' EXIT

        get() {
          curl --silent --show-error --max-time 10 --unix-socket sockets/web "$@"
        }
        for _ in $(seq 50); do
          if [ -S sockets/web ] && [ -S sockets/upstream ]; then break; fi
          sleep 0.1
        done

        expect() {
          local path="$1" status="$2" cache="$3" got
          got="$(get --output body --dump-header headers --write-out '%{http_code}' \
            "http://admin$path")"
          if [ "$got" != "$status" ]; then
            echo "$path: status $got, expected $status" >&2
            exit 1
          fi
          grep --quiet --ignore-case "^content-security-policy: frame-ancestors 'none'" headers
          grep --quiet --ignore-case '^x-content-type-options: nosniff' headers
          grep --quiet --ignore-case '^x-robots-tag: noindex' headers
          if [ -n "$cache" ]; then
            grep --quiet --ignore-case "^cache-control: $cache" headers
          fi
        }
        expect /healthz 204 no-store
        for page in / /account /admins /controls /crons /keysets /logs /mcp-calls /mcp-tokens \
          /melts /messages; do
          expect "$page" 200 no-store
          grep --quiet 'http-equiv="content-security-policy"' body
          test "$(grep --only-matching '<title>' body | wc --lines)" = 1
        done
        expect /nothing 404 ""
        grep --quiet '<html' body
        test "$(grep --only-matching '<title>.*</title>' body)" = \
          '<title>serialmint admin</title>'
        expect /fonts/libre-franklin/latin.woff2 200 'public, max-age=86400'
        script="$(cd ${web} && find _app/immutable -name '*.js' | sort | head --lines 1)"
        expect "/$script" 200 'public, max-age=31536000, immutable'

        method=/serialmint.admin.v1.AdminService/WhoAmI
        get --request POST --data-binary ask --header 'Authorization: Bearer token' \
          --header 'Content-Type: application/grpc-web+proto' \
          --header 'X-Forwarded-For: 100.64.0.7' "http://admin$method" > answer
        jq --exit-status --arg path "$method" '
          .method == "POST" and .path == $path and .body == "ask"
          and .headers.authorization == "Bearer token"
          and .headers["content-type"] == "application/grpc-web+proto"
          and (.headers["x-forwarded-for"] | startswith("100.64.0.7, "))' answer
        head --bytes 70000 /dev/zero > large
        got="$(get --output body --write-out '%{http_code}' --data-binary @large \
          "http://admin$method")"
        test "$got" = 413

        mkdir "$out"
        ln --symbolic --target-directory="$out" ${web}
      '';
in
{
  inherit imageAt servesAt;
}

FROM gogost/gost:latest AS gost-bin

FROM alpine:3.20
RUN apk add --no-cache python3 ca-certificates
COPY --from=gost-bin /bin/gost /usr/local/bin/gost
COPY entrypoint.py /etc/gost/entrypoint.py
ENTRYPOINT ["python3", "/etc/gost/entrypoint.py"]

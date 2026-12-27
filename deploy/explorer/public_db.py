"""Resolve an Internet database once per worker and pass only the pinned socket."""
import ipaddress
import json
import re
import socket
import subprocess

from admin import Refused


def parse(alias):
    if len(alias) > 1024:
        raise Refused("Database address too long.")
    entry = json.loads(alias[1:])
    if set(entry) != {"kind","host","port","database","schema"} or entry["kind"] not in ("postgres","mysql"):
        raise Refused("Choose PostgreSQL or MySQL.")
    host = entry["host"]
    if (len(host) > 253 or not re.fullmatch(r"[a-zA-Z]{2,63}",host.split(".")[-1])
            or "." not in host or any(not re.fullmatch(r"[a-zA-Z0-9](?:[a-zA-Z0-9-]{0,61}[a-zA-Z0-9])?",s)
                                      for s in host.split("."))
            or host.lower().endswith((".localhost",".local",".internal",".home.arpa"))):
        raise Refused("Enter a public database hostname without a scheme or port.")
    if type(entry["port"]) is not int or not 1 <= entry["port"] <= 65535:
        raise Refused("Enter a valid port.")
    if entry["kind"] == "mysql" and entry["database"] != entry["schema"]:
        raise Refused("Use the database name as the MySQL schema.")
    return entry


def routes(*args):
    return json.loads(subprocess.check_output(["ip","-j","-4","route",*args],timeout=3))


def resolve(host, port):
    try:
        answers = socket.getaddrinfo(host+".",port,type=socket.SOCK_STREAM)
    except socket.gaierror:
        raise Refused("Cannot resolve the database hostname.") from None
    addresses = [ipaddress.ip_address(a[4][0]) for a in answers]
    # Azure's platform service is reachable on a globally numbered address.
    if any(not a.is_global or a.is_multicast or a.is_reserved or str(a) == "168.63.129.16"
           or (a.version == 4 and a in ipaddress.ip_network("192.0.0.0/24")) for a in addresses):
        raise Refused("Private or special destinations require operator approval.")
    ip = next((str(a) for a in addresses if a.version == 4), None)
    if not ip:
        raise Refused("A public IPv4 address is required.")
    route, = routes("get",ip)
    if not any(default.get("gateway") and default["gateway"] == route.get("gateway")
               and default["dev"] == route.get("dev") for default in routes("show","default")):
        raise Refused("Local destinations require operator approval.")
    return ip, port

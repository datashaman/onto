ARG ENGINE=onto:1.47.0
FROM ${ENGINE} AS engine
FROM python:3.13-slim-trixie
COPY --from=engine /usr/local/bin/onto /usr/local/bin/onto
COPY source_worker.py /source_worker.py
COPY relay.py /relay.py
COPY project_worker.py /worker.py
ENV HOME=/tmp TOKIO_WORKER_THREADS=2 RAYON_NUM_THREADS=2
USER 65534:65534
ENTRYPOINT ["timeout","-k","2","40","python3","-B","/worker.py"]

FROM python:3.13-slim-bookworm
RUN pip install --no-cache-dir pymongo==4.15.5
COPY restore.py /app/restore.py
USER 65532:65532
ENTRYPOINT ["python", "-B", "/app/restore.py"]

FROM python:3.11-slim
ENV PYTHONDONTWRITEBYTECODE=1 PYTHONUNBUFFERED=1
WORKDIR /app
RUN pip install --no-cache-dir "fastapi>=0.110" "uvicorn>=0.29" "cryptography>=44" "websockets>=15"
COPY neko_visit/__init__.py neko_visit/crypto.py neko_visit/service.py ./neko_visit/
USER 65534:65534
CMD ["python", "-m", "neko_visit.service", "--host", "0.0.0.0", "--port", "8765"]

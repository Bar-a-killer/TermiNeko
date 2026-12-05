FROM python:3.11-slim

ENV PYTHONDONTWRITEBYTECODE=1 \
    PYTHONUNBUFFERED=1

WORKDIR /app

COPY pyproject.toml README.md ./
COPY neko_api/ ./neko_api/
COPY neko_terminal/ ./neko_terminal/
COPY neko_visit/ ./neko_visit/

RUN python -m pip install --no-cache-dir ".[visit-server]" \
    && python -c "import uvicorn; from neko_visit.service import app; assert app.title"

CMD ["sh", "-c", "exec python -m uvicorn neko_visit.service:app --host 0.0.0.0 --port ${PORT:-8765} --workers 1 --ws-max-size 3000000"]

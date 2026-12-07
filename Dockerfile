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

CMD ["python", "-m", "neko_visit.service"]

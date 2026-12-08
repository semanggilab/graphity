//! Static OpenAPI 3.1 description of the versioned REST surface (T3.07).
//!
//! Hand-maintained on purpose: the surface is small and stable, and a
//! generated schema would pull the API crate into macro land. Keep this in
//! sync with `routes.rs` — `V25` verification greps both.

pub const OPENAPI_JSON: &str = r##"{
  "openapi": "3.1.0",
  "info": {
    "title": "Graphity API",
    "version": "1.0.0",
    "description": "Versioned REST API over the same core as the Graphity CLI and MCP server. Loopback-first: terminate TLS at a reverse proxy for remote access."
  },
  "paths": {
    "/api/v1/workspaces": {
      "get": {
        "summary": "List registered workspaces",
        "security": [{"bearerAuth": []}],
        "responses": {
          "200": {"description": "Workspace list", "content": {"application/json": {"schema": {"type": "object", "properties": {"workspaces": {"type": "array", "items": {"$ref": "#/components/schemas/Workspace"}}}}}}},
          "401": {"$ref": "#/components/responses/Error"}
        }
      }
    },
    "/api/v1/workspaces/{workspace}/projects": {
      "get": {
        "summary": "List projects of one workspace",
        "security": [{"bearerAuth": []}],
        "parameters": [{"name": "workspace", "in": "path", "required": true, "schema": {"type": "string"}}],
        "responses": {
          "200": {"description": "Project list", "content": {"application/json": {"schema": {"type": "object", "properties": {"projects": {"type": "array", "items": {"$ref": "#/components/schemas/Project"}}}}}}},
          "401": {"$ref": "#/components/responses/Error"},
          "403": {"$ref": "#/components/responses/Error"},
          "404": {"$ref": "#/components/responses/Error"}
        }
      }
    },
    "/api/v1/workspaces/{workspace}/query": {
      "post": {
        "summary": "Search the workspace graph (bounded, cursor-paginated)",
        "security": [{"bearerAuth": []}],
        "parameters": [{"name": "workspace", "in": "path", "required": true, "schema": {"type": "string"}}],
        "requestBody": {
          "required": true,
          "content": {"application/json": {"schema": {"$ref": "#/components/schemas/QueryRequest"}}}
        },
        "responses": {
          "200": {"description": "Query response with freshness and coverage state", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/QueryResponse"}}}},
          "400": {"$ref": "#/components/responses/Error"},
          "401": {"$ref": "#/components/responses/Error"},
          "403": {"$ref": "#/components/responses/Error"},
          "404": {"$ref": "#/components/responses/Error"}
        }
      }
    },
    "/api/v1/workspaces/{workspace}/build": {
      "post": {
        "summary": "Start an indexing job for one registered source",
        "security": [{"bearerAuth": []}],
        "parameters": [
          {"name": "workspace", "in": "path", "required": true, "schema": {"type": "string"}},
          {"name": "Idempotency-Key", "in": "header", "required": false, "schema": {"type": "string"}}
        ],
        "requestBody": {
          "required": true,
          "content": {"application/json": {"schema": {"$ref": "#/components/schemas/BuildRequest"}}}
        },
        "responses": {
          "202": {"description": "Indexing job accepted", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/JobAccepted"}}}},
          "400": {"$ref": "#/components/responses/Error"},
          "401": {"$ref": "#/components/responses/Error"},
          "403": {"$ref": "#/components/responses/Error"},
          "404": {"$ref": "#/components/responses/Error"}
        }
      }
    },
    "/api/v1/jobs/{job_id}": {
      "get": {
        "summary": "Poll one indexing job",
        "security": [{"bearerAuth": []}],
        "parameters": [{"name": "job_id", "in": "path", "required": true, "schema": {"type": "string"}}],
        "responses": {
          "200": {"description": "Job status", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/JobStatus"}}}},
          "401": {"$ref": "#/components/responses/Error"},
          "404": {"$ref": "#/components/responses/Error"}
        }
      }
    },
    "/api/v1/workspaces/{workspace}/stats": {
      "get": {
        "summary": "Graph counters for one workspace",
        "security": [{"bearerAuth": []}],
        "parameters": [{"name": "workspace", "in": "path", "required": true, "schema": {"type": "string"}}],
        "responses": {
          "200": {"description": "Node/edge counts", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/Stats"}}}},
          "401": {"$ref": "#/components/responses/Error"},
          "403": {"$ref": "#/components/responses/Error"},
          "404": {"$ref": "#/components/responses/Error"}
        }
      }
    },
    "/healthz": {
      "get": {
        "summary": "Liveness probe (no auth)",
        "responses": {"200": {"description": "Service is up"}}
      }
    }
  },
  "components": {
    "securitySchemes": {
      "bearerAuth": {"type": "http", "scheme": "bearer"}
    },
    "responses": {
      "Error": {
        "description": "Stable error envelope",
        "content": {"application/json": {"schema": {"$ref": "#/components/schemas/Error"}}}
      }
    },
    "schemas": {
      "Workspace": {
        "type": "object",
        "properties": {"id": {"type": "string"}, "slug": {"type": "string"}, "name": {"type": "string"}}
      },
      "Project": {
        "type": "object",
        "properties": {"id": {"type": "string"}, "slug": {"type": "string"}, "name": {"type": "string"}}
      },
      "QueryRequest": {
        "type": "object",
        "required": ["query"],
        "properties": {
          "query": {"type": "string", "maxLength": 4096},
          "project": {"type": "string"},
          "source": {"type": "string"},
          "limit": {"type": "integer", "minimum": 1, "maximum": 100, "default": 30},
          "max_depth": {"type": "integer", "minimum": 0, "maximum": 3, "default": 3},
          "cursor": {"type": "string"},
          "verify_freshness": {"type": "boolean", "default": false}
        }
      },
      "QueryResponse": {
        "type": "object",
        "properties": {
          "workspace_id": {"type": "string"},
          "generation": {"type": "integer"},
          "freshness": {"type": "string"},
          "partial": {"type": "boolean"},
          "results": {"type": "array"},
          "next_cursor": {"type": ["string", "null"]},
          "warnings": {"type": "array"}
        }
      },
      "BuildRequest": {
        "type": "object",
        "required": ["source"],
        "properties": {
          "source": {"type": "string", "description": "Registered source selector (id or slug)"},
          "docs_only": {"type": "boolean", "default": false}
        }
      },
      "JobAccepted": {
        "type": "object",
        "properties": {"job_id": {"type": "string"}, "state": {"type": "string"}}
      },
      "JobStatus": {
        "type": "object",
        "properties": {
          "job_id": {"type": "string"},
          "source": {"type": "string"},
          "state": {"type": "string", "enum": ["running", "succeeded", "failed"]},
          "started_at_unix": {"type": "integer"},
          "finished_at_unix": {"type": ["integer", "null"]},
          "error": {"type": ["string", "null"]}
        }
      },
      "Stats": {
        "type": "object",
        "properties": {
          "workspace": {"type": "string"},
          "nodes": {"type": "integer"},
          "edges": {"type": "integer"}
        }
      },
      "Error": {
        "type": "object",
        "properties": {
          "error": {
            "type": "object",
            "properties": {
              "code": {"type": "string", "enum": ["invalid_request", "unauthorized", "forbidden", "not_found", "method_not_allowed", "payload_too_large", "too_many_requests", "internal"]},
              "message": {"type": "string"}
            }
          }
        }
      }
    }
  }
}"##;

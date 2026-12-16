use tracing::debug;

/// Transforms SQL dump to be compatible with Supabase target project
pub struct SqlTransformer;

impl SqlTransformer {
    /// Apply all Supabase-specific transformations to SQL dump
    pub fn transform(sql: &str) -> String {
        let mut result = String::with_capacity(sql.len());

        for line in sql.lines() {
            let trimmed = line.trim();
            let comment_out = matches!(
                trimmed,
                "DROP SCHEMA IF EXISTS \"auth\";"
                    | "CREATE SCHEMA \"auth\";"
                    | "DROP SCHEMA IF EXISTS \"storage\";"
                    | "CREATE SCHEMA \"storage\";"
            ) || trimmed
                .starts_with("ALTER DEFAULT PRIVILEGES FOR ROLE \"supabase_admin\"");

            if comment_out {
                result.push_str("-- ");
            }
            result.push_str(line);
            result.push('\n');
        }

        debug!("Applied SQL transformations for Supabase compatibility");
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_comment_auth_schema() {
        let input = r#"
DROP SCHEMA IF EXISTS "auth";
CREATE SCHEMA "auth";
DROP SCHEMA IF EXISTS "public";
"#;
        let result = SqlTransformer::transform(input);
        assert!(result.contains("-- DROP SCHEMA IF EXISTS \"auth\";"));
        assert!(result.contains("-- CREATE SCHEMA \"auth\";"));
        assert!(result.contains("DROP SCHEMA IF EXISTS \"public\";"));
    }

    #[test]
    fn test_comment_storage_schema() {
        let input = r#"
DROP SCHEMA IF EXISTS "storage";
CREATE SCHEMA "storage";
"#;
        let result = SqlTransformer::transform(input);
        assert!(result.contains("-- DROP SCHEMA IF EXISTS \"storage\";"));
        assert!(result.contains("-- CREATE SCHEMA \"storage\";"));
    }

    #[test]
    fn test_comment_supabase_admin() {
        let input = r#"
ALTER DEFAULT PRIVILEGES FOR ROLE "supabase_admin" IN SCHEMA "public" GRANT ALL ON TABLES TO "postgres";
ALTER DEFAULT PRIVILEGES FOR ROLE "supabase_admin" IN SCHEMA "public" GRANT ALL ON SEQUENCES TO "postgres";
"#;
        let result = SqlTransformer::transform(input);
        assert!(result.contains("-- ALTER DEFAULT PRIVILEGES FOR ROLE \"supabase_admin\""));
    }

    #[test]
    fn test_preserves_non_schema_statements_and_trailing_newline() {
        let input =
            "SELECT 'DROP SCHEMA IF EXISTS \"auth\";';\nCREATE TABLE public.items (id int);";
        let result = SqlTransformer::transform(input);
        assert!(result.contains("SELECT 'DROP SCHEMA IF EXISTS \"auth\";';"));
        assert!(result.ends_with('\n'));
    }
}

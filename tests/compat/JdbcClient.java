import java.sql.Connection;
import java.sql.DriverManager;
import java.sql.PreparedStatement;
import java.sql.ResultSet;
import java.sql.Statement;

/** compat matrix: PostgreSQL JDBC（连接、Statement、PreparedStatement） */
public final class JdbcClient {
    public static void main(String[] args) throws Exception {
        String url = args[0];
        String user = args.length > 1 ? args[1] : "test";
        try {
            Class.forName("org.postgresql.Driver");
        } catch (ClassNotFoundException ignored) {
            // 新版驱动通过 SPI 自动注册
        }

        try (Connection conn = DriverManager.getConnection(url, user, "")) {
            conn.setAutoCommit(false);
            try (Statement st = conn.createStatement()) {
                st.execute("DROP TABLE IF EXISTS compat_jdbc");
                st.execute(
                        "CREATE TABLE compat_jdbc (id BIGINT PRIMARY KEY, name TEXT NOT NULL)");
            }

            try (PreparedStatement ps =
                    conn.prepareStatement("INSERT INTO compat_jdbc VALUES (?, ?)")) {
                ps.setLong(1, 1);
                ps.setString(2, "alice");
                ps.executeUpdate();
            }
            conn.commit();

            try (PreparedStatement ps =
                    conn.prepareStatement("SELECT name FROM compat_jdbc WHERE id = ?")) {
                ps.setLong(1, 1);
                try (ResultSet rs = ps.executeQuery()) {
                    if (!rs.next() || !"alice".equals(rs.getString(1))) {
                        throw new IllegalStateException("unexpected row");
                    }
                }
            }

            try (Statement st = conn.createStatement();
                    ResultSet rs = st.executeQuery("SELECT count(*) FROM compat_jdbc")) {
                if (!rs.next() || rs.getLong(1) != 1) {
                    throw new IllegalStateException("unexpected count");
                }
            }

            conn.rollback();

            try (Statement st = conn.createStatement()) {
                st.execute("DROP TABLE compat_jdbc");
            }
            conn.commit();
        }
        System.out.println("jdbc ok");
    }
}

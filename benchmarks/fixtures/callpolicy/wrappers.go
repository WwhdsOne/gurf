package callpolicy

import (
	"database/sql"
	"fmt"
	"net/http"
)

func opened(source string, field string) {
	db, _ := sql.Open("sample", "")
	defer db.Close()
	stmt := fmt.Sprintf("SELECT %s FROM items", field)
	_, _ = db.Query(stmt)
	_, _ = db.Query("SELECT " + field + " FROM items")
	stmt2 := fmt.Sprintf("SELECT * FROM %s", source)
	_ = db.QueryRow(stmt2).Scan(&field)
}
func shadow(db *sql.DB, field string) {
	stmt := fmt.Sprintf("SELECT %s FROM items", field)
	{
		db := Local{}
		db.Query(stmt)
	}
	db.Query(stmt)
}
func grouped(a, b *http.Request) {
	a.ParseMultipartForm(64)
	b.ParseMultipartForm(64)
}
func throughAlias(r *http.Request, trail []*http.Request) error {
	h := r.Header
	h.Set("Cookie", "")
	other := r
	other.Header.Set("Authorization", "")
	return nil
}

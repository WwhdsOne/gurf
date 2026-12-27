package callpolicy

import (
	"context"
	"database/sql"
	"fmt"
	"net/http"
)

const template = "SELECT title FROM books WHERE tag = %s"

func statements(ctx context.Context, db *sql.DB, tag string, id int) {
	a := fmt.Sprintf("SELECT title FROM %s", tag)
	db.Query(a)
	db.Query(a)
	b := fmt.Sprintf("SELECT title FROM %d", id)
	db.Query(b)
	c := fmt.Sprintf("SELECT title FROM %s", "books")
	db.Query(c)
	d := fmt.Sprintf("%% %s", tag)
	db.Query(d)
	e := fmt.Sprintf(template, tag)
	db.Query(e)
	g := fmt.Sprintf("SELECT title "+"FROM %s", tag)
	db.QueryRowContext(ctx, g)
	var h = fmt.Sprintf("SELECT title FROM %s", tag)
	db.Query(h)
	i := "text " + tag
	db.Query(i)
	known := "books"
	db.Query("SELECT title FROM " + known)
	j := "SELECT title FROM books"
	j += " WHERE tag=" + tag
	db.Query(j)
	k := "SELECT title FROM books"
	k += tag
	db.Query(k)
	n := "SELECT " + tag
	db.Query(n)
	db.Query(n)
	db.Query("SELECT " + tag) // #nosec G202
}
func handle(db *sql.DB, tag string) error {
	var result string
	err := db.QueryRow("SELECT title FROM " + tag).Scan(&result)
	return err
}
func capInput(req *http.Request) {
	r := req
	_ = r.ParseMultipartForm(8)
	r.ParseMultipartForm(8) // #nosec G120
}
func callbacks(req *http.Request, trail []*http.Request) error {
	req.Header = make(http.Header)
	req.Header.Add("X-Test", "")
	req.Header.Set("cookie", "") // #nosec G119
	return nil
}
func noop() {
	req := &http.Request{}
	req.ParseMultipartForm(8)
}

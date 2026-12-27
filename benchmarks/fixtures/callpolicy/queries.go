package callpolicy

import (
	"context"
	s "database/sql"
	f "fmt"
)

func catalog(db *s.DB, name string, n int) {
	db.Query("SELECT label FROM items WHERE kind = ?", name)
	db.Query("SELECT label FROM items WHERE kind = " + name)
	db.Query(f.Sprintf("SELECT label FROM items WHERE kind = %s", name))
	db.Query(f.Sprintf("SELECT label FROM items WHERE id = %d", n))
	db.Query(f.Sprintf("SELECT label FROM items WHERE kind = %s", "demo"))
	db.Query("SELECT label " + "FROM items")
	db.Query("example " + name)
	_ = f.Sprintf("SELECT label FROM items WHERE kind = %s", name)
}
func aliases(ctx context.Context, tx *s.Tx, conn *s.Conn, name string) {
	a := f.Sprintf("select label from items where kind = %s", name)
	_, _ = tx.QueryContext(ctx, a)
	b := "SELECT name FROM " + name
	_, _ = conn.PrepareContext(ctx, b)
	tx.QueryRow("SELECT label FROM items WHERE kind = " + name)
	_, _ = tx.Exec("UPDATE items SET label = " + name)
	_, _ = tx.Prepare(f.Sprintf("SELECT label FROM %s", name))
}

type Local struct{}

func (Local) Query(q string) {}
func other(db Local, name string) {
	db.Query("SELECT label FROM " + name)
}

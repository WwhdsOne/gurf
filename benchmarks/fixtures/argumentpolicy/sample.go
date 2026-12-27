package argumentpolicy

import (
	"bufio"
	"context"
	db "database/sql"
	"net/http"
	file "os"
	build "os/exec"
	p "path/filepath"
)

func Statements(ctx context.Context, store *db.DB, tx *db.Tx, input *bufio.Scanner) {
	label := input.Text()
	_, _ = store.Query(label)
	_, _ = store.ExecContext(ctx, label)
	_, _ = tx.Prepare(label)
	_, _ = store.Query("sample", label)
	_, _ = tx.ExecContext(ctx, "sample", label)
	label = "sample"
	_, _ = store.Query(label)
}
func Options(ctx context.Context, input *bufio.Scanner) {
	label := input.Text()
	_ = build.Command(label)
	_ = build.CommandContext(ctx, label)
	_ = build.Command("sample", label)
	_ = build.Command("sample")
	label = "sample"
	_ = build.Command(label)
}
func Names(input *bufio.Scanner) {
	label := input.Text()
	_, _ = file.Stat(label)
	_, _ = file.Open(p.Join("docs", label))
	_, _ = file.ReadFile(p.Base(label))
	_, _ = file.Stat("sample")
}
func Requests(ctx context.Context, input *bufio.Scanner) {
	label := input.Text()
	_, _ = http.NewRequest("GET", label, nil)
	_, _ = http.NewRequestWithContext(ctx, "GET", label, nil)
	_, _ = http.NewRequest(label, "", nil)
	_, _ = http.NewRequest("GET", "", nil)
}

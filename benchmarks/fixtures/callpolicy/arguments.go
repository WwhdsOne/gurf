package callpolicy

import (
	"context"
	p "os/exec"
	"strings"
)

func makeCommands(ctx context.Context, title string, tool string) {
	const name = "sample-renderer"
	_ = p.Command(name, "sample")
	_ = p.Command(tool)
	_ = p.Command(name, title)
	_ = p.CommandContext(ctx, name, title)
	_ = p.Command(name, "sample-"+title)
	_ = p.Command(name, strings.ToUpper(title))
	literal := "example"
	_ = p.Command(name, literal)
	dynamic := strings.TrimSpace(title)
	_ = p.Command(name, dynamic)
	_ = p.Command(dynamic)
	_ = p.Command(name, title) // #nosec G204
}

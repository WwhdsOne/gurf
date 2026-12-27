package files

import (
	"fmt"
	fs "os"
)

func store(name string) error {
	fs.MkdirAll(name, 0o755)
	if err := fs.Chmod(name, 0600); err != nil {
		return err
	}
	_ = fs.Chmod(name, 0o644)
	_, _ = fs.OpenFile(name, fs.O_RDONLY, 0640)
	_, _ = fs.Create(name)
	fs.Remove(name)
	fs.RemoveAll(name) // #nosec G104
	fmt.Println(name)
	return fs.WriteFile(name, nil, 0o644)
}

func Run(name string) {
	defer store(name)
	go store(name)
	store(name)
}

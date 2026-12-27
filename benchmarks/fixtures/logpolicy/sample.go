package logpolicy

import (
	"bufio"
	"log"
	"log/slog"
	"os"
	"strconv"
	"strings"
)

func Messages(reader *bufio.Scanner) {
	label := os.Getenv("SAMPLE_LABEL")
	log.Print(label)
	log.Println("label", label)
	log.Printf("value=%s", label)
	slog.Warn(label)
	slog.Warn("label", "value", label)
	log.Print(strconv.Quote(label))
	log.Println(strings.ReplaceAll(label, " ", "_"))
	log.Print(reader.Text())
}
func Joined(flag bool) {
	label := "default"
	if flag {
		label = os.Getenv("SAMPLE_LABEL")
	}
	slog.Info(label)
	label = "reset"
	slog.Info(label)
}
func Both(flag bool) {
	label := os.Getenv("SAMPLE_LABEL")
	if flag {
		label = "yes"
	} else {
		label = "no"
	}
	log.Print(label)
}
func Loop(n int) {
	label := "default"
	for i := 0; i < n; i++ {
		log.Print(label)
		label = os.Getenv("SAMPLE_LABEL")
	}
	log.Print(label)
}

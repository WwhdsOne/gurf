package check
import "os"
func Skip() {
    os.Remove("skipped")
}

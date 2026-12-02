<?php
// Regenerates tests/fixtures/php_oracle.json: `php tests/fixtures/generate.php`.
//
// It runs the real spatie/laravel-schemaless-attributes on a Laravel model, with no database, over random documents
// and operations. Every expected value is what that PHP code answers; the Rust tests compare against it.
//
// The vendor directory comes from any Laravel app that requires spatie/laravel-schemaless-attributes:
//   VENDOR=/path/to/app/vendor php tests/fixtures/generate.php
// Other knobs: SEED=1 COUNT=3000.

error_reporting(E_ALL);
set_error_handler(function ($level, $message) {
    throw new ErrorException($message, 0, $level);
});

$vendor = getenv('VENDOR');
if (! $vendor) {
    fwrite(STDERR, "Set VENDOR to the vendor directory of a Laravel app that requires spatie/laravel-schemaless-attributes.\n");
    exit(1);
}
require $vendor . '/autoload.php';

use Illuminate\Database\Eloquent\Model;
use Spatie\SchemalessAttributes\SchemalessAttributesTrait;

class Probe extends Model
{
    use SchemalessAttributesTrait;

    public $schemalessAttributes = ['extra'];

    protected $guarded = [];
}

mt_srand((int) (getenv('SEED') ?: 20261201));
$count = (int) (getenv('COUNT') ?: 3000);

const KEYS = ['a', 'b', 'c', 'd', '0', '1', '2', '10', '01', '-0', '-1', 'x y', 'a.b', '*', '{first}', 'ñ', ''];
const SEGMENTS = ['a', 'b', 'c', 'd', '0', '1', '2', '10', '01', 'x', '*', '{first}', '{last}', '\*', '\{first}', '', '-1'];

function pick(array $options)
{
    return $options[mt_rand(0, count($options) - 1)];
}

function chance(int $percent): bool
{
    return mt_rand(1, 100) <= $percent;
}

/** A random JSON text. Objects can carry numeric keys, which PHP reads as integers. */
function document(int $depth): string
{
    $roll = mt_rand(1, 100);
    if ($depth <= 0 || $roll <= 35) {
        return scalar();
    }
    $size = mt_rand(0, 4);
    if ($roll <= 60) {
        $items = [];
        for ($i = 0; $i < $size; $i++) {
            $items[] = document($depth - 1);
        }

        return '[' . implode(',', $items) . ']';
    }
    $keys = KEYS;
    shuffle($keys);
    $members = [];
    foreach (array_slice($keys, 0, $size) as $key) {
        $members[] = json_encode((string) $key) . ':' . document($depth - 1);
    }

    return '{' . implode(',', $members) . '}';
}

function scalar(): string
{
    return pick(['null', 'true', 'false', '0', '1', '-7', '42', '1.5', '-0.25', '2.0', '""', '"a"', '"x y"', '"12"', '"0"']);
}

/** A path: made up from the usual segments, or walked down the current document so it often hits. */
function path($array): string
{
    if (is_array($array) && $array !== [] && chance(65)) {
        $parts = [];
        $node = $array;
        while (is_array($node) && $node !== [] && count($parts) < 4 && chance(80)) {
            $key = pick(array_keys($node));
            $parts[] = (string) $key;
            $node = $node[$key];
        }
        if (chance(15)) {
            $parts[] = pick(SEGMENTS);
        }
        if ($parts !== []) {
            return implode('.', $parts);
        }
    }
    $parts = [];
    for ($i = mt_rand(1, 3); $i > 0; $i--) {
        $parts[] = pick(SEGMENTS);
    }

    return implode('.', $parts);
}

function show($value): string
{
    return json_encode($value, JSON_UNESCAPED_SLASHES | JSON_UNESCAPED_UNICODE);
}

$initials = ['null', '""', '"invalid"', '5', '"text"', '[]', '{}', 'true', '{"a":', '[1,2,3]', '{"0":"a","1":"b"}'];
$default = "\0default";

$cases = [];
$skipped = 0;
for ($n = 0; $n < $count; $n++) {
    $raw = chance(15) ? null : (chance(25) ? pick($initials) : document(3));
    if ($raw === '"invalid"') {
        $raw = 'invalid';
    } elseif ($raw === '"text"') {
        $raw = 'text';
    }
    $model = new Probe();
    $model->setRawAttributes(['extra' => $raw]);

    $ops = [];
    for ($i = mt_rand(1, 7); $i > 0; $i--) {
        $current = $model->extra->toArray();
        $kind = pick(['get', 'get', 'set', 'set', 'merge', 'forget', 'forget_many', 'fill', 'is_set', 'has', 'len']);
        $op = ['op' => $kind];
        try {
            switch ($kind) {
                case 'get':
                    $op['path'] = path($current);
                    $found = $model->extra->get($op['path'], $default);
                    $op['expect'] = $found === $default ? ['found' => false] : ['found' => true, 'value' => $found];
                    break;
                case 'set':
                    $op['path'] = path($current);
                    $op['value'] = json_decode(document(2), true);
                    $model->extra->set($op['path'], $op['value']);
                    break;
                case 'fill':
                    $op['path'] = path($current);
                    $op['value'] = json_decode(document(2), true);
                    $items = $model->extra->toArray();
                    data_set($items, $op['path'], $op['value'], false);
                    $model->extra = $items;
                    break;
                case 'merge':
                    $op['value'] = json_decode(chance(70) ? document(1) : pick(['[1,2]', '{"a":1,"0":"z"}', '{}', '[]']), true);
                    if (! is_array($op['value'])) {
                        $op['value'] = ['a' => $op['value']];
                    }
                    $model->extra->set($op['value']);
                    break;
                case 'forget':
                    $op['path'] = path($current);
                    $model->extra->forget($op['path']);
                    break;
                case 'forget_many':
                    $op['paths'] = [path($current), path($current)];
                    $model->extra->forget($op['paths']);
                    break;
                case 'is_set':
                    $op['path'] = path($current);
                    $op['expect'] = isset($model->extra->{$op['path']});
                    break;
                case 'has':
                    $op['path'] = pick(KEYS);
                    $op['expect'] = $model->extra->offsetExists($op['path']);
                    break;
                case 'len':
                    $op['expect'] = count($model->extra);
                    break;
            }
            $op['state'] = show($model->extra->toArray());
        } catch (Throwable $error) {
            $op['error'] = get_class($error);
            $skipped++;
            unset($op['expect']);
        }
        $ops[] = $op;
    }
    $cases[] = ['initial' => $raw, 'ops' => $ops];
}

$file = __DIR__ . '/php_oracle.json';
file_put_contents($file, json_encode(['laravel' => \Illuminate\Foundation\Application::VERSION, 'cases' => $cases], JSON_UNESCAPED_SLASHES | JSON_UNESCAPED_UNICODE));
fwrite(STDERR, count($cases) . " cases, $skipped operations threw in PHP and are skipped\n");

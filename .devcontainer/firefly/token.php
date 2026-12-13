<?php

// Run by the service `firefly-init` (compose.yaml) on the database of `firefly` once it is healthy:
// makes sure the dummy instance has its user and writes a new personal access token of that user
// to the path in $FIREFLY_TOKEN_FILE, readable by the dev container. Firefly has no command for
// either outside its test environment.

declare(strict_types=1);

require '/var/www/html/vendor/autoload.php';
$app = require '/var/www/html/bootstrap/app.php';
$app->make(Illuminate\Contracts\Console\Kernel::class)->bootstrap();

use FireflyIII\Events\Security\System\NewUserRegistered;
use FireflyIII\Notifications\Notifiables\OwnerNotifiable;
use FireflyIII\Repositories\User\UserRepositoryInterface;
use FireflyIII\User;
use Illuminate\Support\Facades\Hash;
use Illuminate\Support\Str;
use Laravel\Passport\ClientRepository;

const TOKEN_NAME = 'zettel-scan-dev';

$email = getenv('FIREFLY_USER_EMAIL') ?: 'dev@zettel-scan.invalid';
$tokenFile = getenv('FIREFLY_TOKEN_FILE') ?: '/firefly-token/token';

$user = User::where('email', $email)->first();
if (null === $user) {
    // as `php artisan system:create-first-user` does; nobody logs in, so the password is thrown away
    $user = app(UserRepositoryInterface::class)->store(
        ['blocked' => false, 'blocked_code' => null, 'email' => $email, 'role' => 'owner']
    );
    $user->password = Hash::make(Str::random(32));
    $user->save();
    event(new NewUserRegistered(new OwnerNotifiable(), $user));
    fwrite(STDOUT, "created the user {$email}\n");
}

// the user provider of the guard `api` (config/auth.php)
$provider = config('auth.guards.api.provider');
$clients = app(ClientRepository::class);
try {
    $clients->personalAccessClient($provider);
} catch (RuntimeException) {
    $clients->createPersonalAccessGrantClient('zettel-scan-dev personal access', $provider);
    fwrite(STDOUT, "created the personal access client\n");
}

$user->tokens()->where('name', TOKEN_NAME)->delete();
$token = $user->createToken(TOKEN_NAME)->accessToken;

// written whole or not at all; readable by the dev container's user
$tmp = $tokenFile . '.tmp';
file_put_contents($tmp, $token . "\n");
chmod($tmp, 0644);
rename($tmp, $tokenFile);
fwrite(STDOUT, "wrote a token to {$tokenFile}\n");
